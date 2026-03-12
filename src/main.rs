use clap::Parser;
use log::{debug, error, info, warn};
use std::fs;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread;
use std::time::Duration;

#[derive(Parser, Debug)]
#[command(
    name = "masfl",
    about = "macOS-style automatic swap management for Linux"
)]
struct Args {
    /// Directory to create swap files in
    #[arg(long, default_value = "/var/lib/masfl")]
    swap_dir: PathBuf,

    /// Maximum number of swap files to manage
    #[arg(long, default_value_t = 4)]
    max_swap_files: u32,

    /// Size of each swap file (e.g. 1G, 512M)
    #[arg(long, default_value = "1G")]
    swap_size: String,

    /// Seconds between memory pressure checks
    #[arg(long, default_value_t = 3)]
    poll_interval: u64,

    /// PSI some avg10 threshold to trigger swap creation
    #[arg(long, default_value_t = 10.0)]
    pressure_threshold: f64,

    /// MemAvailable percentage below which to create swap (fallback when PSI unavailable)
    #[arg(long, default_value_t = 15)]
    mem_threshold_low: u64,

    /// MemAvailable percentage above which to remove excess swap (fallback when PSI unavailable)
    #[arg(long, default_value_t = 50)]
    mem_threshold_high: u64,

    /// Keep swap files in place on exit (reused on next start)
    #[arg(long)]
    keep_swap: bool,

    /// Log what would be done without making changes
    #[arg(long)]
    dry_run: bool,
}

#[derive(Debug, Default)]
struct MemInfo {
    mem_total_kb: u64,
    mem_available_kb: u64,
    swap_total_kb: u64,
    swap_free_kb: u64,
}

#[derive(Debug, Default)]
struct PressureInfo {
    some_avg10: f64,
    some_avg60: f64,
    some_avg300: f64,
}

#[derive(Debug, Clone)]
struct ManagedSwap {
    path: PathBuf,
}

fn parse_meminfo() -> io::Result<MemInfo> {
    let content = fs::read_to_string("/proc/meminfo")?;
    let mut info = MemInfo::default();

    for line in content.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 2 {
            continue;
        }
        match parts[0] {
            "MemTotal:" => info.mem_total_kb = parts[1].parse().unwrap_or(0),
            "MemAvailable:" => info.mem_available_kb = parts[1].parse().unwrap_or(0),
            "SwapTotal:" => info.swap_total_kb = parts[1].parse().unwrap_or(0),
            "SwapFree:" => info.swap_free_kb = parts[1].parse().unwrap_or(0),
            _ => {}
        }
    }

    Ok(info)
}

fn parse_pressure() -> io::Result<PressureInfo> {
    let content = fs::read_to_string("/proc/pressure/memory")?;
    let mut info = PressureInfo::default();

    for line in content.lines() {
        if let Some(rest) = line.strip_prefix("some") {
            for part in rest.split_whitespace() {
                if let Some(val) = part.strip_prefix("avg10=") {
                    info.some_avg10 = val.parse().unwrap_or(0.0);
                } else if let Some(val) = part.strip_prefix("avg60=") {
                    info.some_avg60 = val.parse().unwrap_or(0.0);
                } else if let Some(val) = part.strip_prefix("avg300=") {
                    info.some_avg300 = val.parse().unwrap_or(0.0);
                }
            }
        }
    }

    Ok(info)
}

fn get_active_swaps() -> io::Result<Vec<String>> {
    let content = fs::read_to_string("/proc/swaps")?;
    let mut swaps = Vec::new();

    for line in content.lines().skip(1) {
        if let Some(path) = line.split_whitespace().next() {
            swaps.push(path.to_string());
        }
    }

    Ok(swaps)
}

fn find_managed_swaps(swap_dir: &Path) -> Vec<ManagedSwap> {
    let mut swaps = Vec::new();

    if let Ok(entries) = fs::read_dir(swap_dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(name) = path.file_name().and_then(|n| n.to_str())
                && name.starts_with("swap.")
            {
                swaps.push(ManagedSwap { path });
            }
        }
    }

    swaps.sort_by(|a, b| a.path.cmp(&b.path));
    swaps
}

fn next_swap_index(swap_dir: &Path) -> u32 {
    let managed = find_managed_swaps(swap_dir);
    let mut max_index = 0;

    for swap in &managed {
        if let Some(name) = swap.path.file_name().and_then(|n| n.to_str())
            && let Some(idx_str) = name.strip_prefix("swap.")
            && let Ok(idx) = idx_str.parse::<u32>()
        {
            max_index = max_index.max(idx);
        }
    }

    if managed.is_empty() { 0 } else { max_index + 1 }
}

fn create_swap_file(path: &Path, size: &str, dry_run: bool) -> io::Result<()> {
    if dry_run {
        info!(
            "[dry-run] would create swap file: {} (size: {})",
            path.display(),
            size
        );
        return Ok(());
    }

    info!("creating swap file: {} (size: {})", path.display(), size);

    let status = Command::new("fallocate")
        .args(["-l", size])
        .arg(path)
        .status()?;
    if !status.success() {
        return Err(io::Error::other("fallocate failed"));
    }

    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;

    let status = Command::new("mkswap").arg(path).status()?;
    if !status.success() {
        fs::remove_file(path).ok();
        return Err(io::Error::other("mkswap failed"));
    }

    let status = Command::new("swapon").arg(path).status()?;
    if !status.success() {
        fs::remove_file(path).ok();
        return Err(io::Error::other("swapon failed"));
    }

    info!("swap file activated: {}", path.display());
    Ok(())
}

fn remove_swap_file(path: &Path, dry_run: bool) -> io::Result<()> {
    if dry_run {
        info!("[dry-run] would remove swap file: {}", path.display());
        return Ok(());
    }

    info!("deactivating swap file: {}", path.display());

    let status = Command::new("swapoff").arg(path).status()?;
    if !status.success() {
        return Err(io::Error::other("swapoff failed"));
    }

    fs::remove_file(path)?;
    info!("swap file removed: {}", path.display());
    Ok(())
}

fn is_swap_active(path: &Path) -> bool {
    let path_str = path.to_string_lossy();
    match get_active_swaps() {
        Ok(swaps) => swaps.iter().any(|s| s == path_str.as_ref()),
        Err(_) => false,
    }
}

static RUNNING: AtomicBool = AtomicBool::new(true);

fn main() {
    let args = Args::parse();
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info")).init();

    if args.dry_run {
        info!("running in dry-run mode - no changes will be made");
    }

    // Check required binaries exist (skip in dry-run mode)
    if !args.dry_run {
        check_dependencies();
    }

    // Check PSI availability once at startup
    let psi_available = parse_pressure().is_ok();
    if psi_available {
        info!("PSI available, using /proc/pressure/memory for pressure detection");
    } else {
        info!(
            "PSI unavailable, using MemAvailable fallback (low={}%, high={}%)",
            args.mem_threshold_low, args.mem_threshold_high
        );
    }

    info!(
        "masfl starting: swap_dir={}, max_swap_files={}, swap_size={}, poll_interval={}s, pressure_threshold={}",
        args.swap_dir.display(),
        args.max_swap_files,
        args.swap_size,
        args.poll_interval,
        args.pressure_threshold,
    );

    // Set up signal handler for graceful shutdown
    signal_hook(&RUNNING);

    // Ensure swap directory exists
    if !args.dry_run
        && let Err(e) = fs::create_dir_all(&args.swap_dir)
    {
        error!(
            "failed to create swap directory {}: {}",
            args.swap_dir.display(),
            e
        );
        std::process::exit(1);
    }

    // Reconcile state: ensure existing files are actually swapon
    let managed = find_managed_swaps(&args.swap_dir);
    if !managed.is_empty() {
        info!(
            "found {} existing managed swap file(s), reconciling state",
            managed.len()
        );
        for swap in &managed {
            if !is_swap_active(&swap.path) {
                if args.dry_run {
                    info!(
                        "[dry-run] would activate existing swap: {}",
                        swap.path.display()
                    );
                } else {
                    info!("activating existing swap: {}", swap.path.display());
                    let _ = Command::new("swapon").arg(&swap.path).status();
                }
            }
        }
    } else {
        // Pre-allocate one swap file at startup if directory is empty
        let swap_path = args.swap_dir.join("swap.0");
        info!("pre-allocating initial swap file");
        if let Err(e) = create_swap_file(&swap_path, &args.swap_size, args.dry_run) {
            error!("failed to pre-allocate swap file: {}", e);
        }
    }

    while RUNNING.load(Ordering::Relaxed) {
        if let Err(e) = check_and_manage(&args, psi_available) {
            warn!("error during check cycle: {}", e);
        }
        for _ in 0..args.poll_interval {
            if !RUNNING.load(Ordering::Relaxed) {
                break;
            }
            thread::sleep(Duration::from_secs(1));
        }
    }

    info!("masfl shutting down");
    if args.keep_swap {
        info!("--keep-swap enabled, leaving swap files in place");
    } else {
        cleanup_on_exit(&args);
    }
}

fn signal_hook(running: &'static AtomicBool) {
    unsafe {
        nix::sys::signal::signal(
            nix::sys::signal::Signal::SIGTERM,
            nix::sys::signal::SigHandler::Handler(handle_signal),
        )
        .ok();
        nix::sys::signal::signal(
            nix::sys::signal::Signal::SIGINT,
            nix::sys::signal::SigHandler::Handler(handle_signal),
        )
        .ok();
    }

    // Store reference so handler can access it
    // We use a static AtomicBool so the extern fn can access it
    let _ = running;
}

extern "C" fn handle_signal(_: nix::libc::c_int) {
    RUNNING.store(false, Ordering::Relaxed);
}

fn check_and_manage(args: &Args, psi_available: bool) -> io::Result<()> {
    let meminfo = parse_meminfo()?;

    let managed = find_managed_swaps(&args.swap_dir);
    let managed_count = managed.len() as u32;

    let (high_pressure, low_pressure) = if psi_available {
        let pressure = match parse_pressure() {
            Ok(p) => p,
            Err(e) => {
                debug!("could not read pressure info: {}", e);
                PressureInfo::default()
            }
        };

        debug!(
            "mem: total={}kB avail={}kB swap_total={}kB swap_free={}kB | psi: some avg10={:.2} avg60={:.2} avg300={:.2} | managed_swaps={}",
            meminfo.mem_total_kb,
            meminfo.mem_available_kb,
            meminfo.swap_total_kb,
            meminfo.swap_free_kb,
            pressure.some_avg10,
            pressure.some_avg60,
            pressure.some_avg300,
            managed_count,
        );

        (
            pressure.some_avg10 >= args.pressure_threshold,
            pressure.some_avg10 < (args.pressure_threshold * 0.2),
        )
    } else {
        let mem_avail_pct = if meminfo.mem_total_kb > 0 {
            (meminfo.mem_available_kb as f64 / meminfo.mem_total_kb as f64) * 100.0
        } else {
            100.0
        };

        debug!(
            "mem: total={}kB avail={}kB ({:.1}%) swap_total={}kB swap_free={}kB | mode=memavail_fallback | managed_swaps={}",
            meminfo.mem_total_kb,
            meminfo.mem_available_kb,
            mem_avail_pct,
            meminfo.swap_total_kb,
            meminfo.swap_free_kb,
            managed_count,
        );

        (
            mem_avail_pct < args.mem_threshold_low as f64,
            mem_avail_pct > args.mem_threshold_high as f64,
        )
    };

    // Create swap if pressure is high and we haven't hit the limit
    if high_pressure && managed_count < args.max_swap_files {
        let idx = next_swap_index(&args.swap_dir);
        let swap_path = args.swap_dir.join(format!("swap.{}", idx));
        info!("high memory pressure detected, creating swap file");
        if let Err(e) = create_swap_file(&swap_path, &args.swap_size, args.dry_run) {
            error!("failed to create swap file: {}", e);
        }
    }

    // Remove excess swap when pressure is low and swap is mostly unused
    // Keep at least 1 swap file (the pre-allocated buffer)
    if low_pressure && managed_count > 1 {
        let swap_used_kb = meminfo.swap_total_kb.saturating_sub(meminfo.swap_free_kb);
        let swap_usage_pct = if meminfo.swap_total_kb > 0 {
            (swap_used_kb as f64 / meminfo.swap_total_kb as f64) * 100.0
        } else {
            0.0
        };

        if swap_usage_pct < 5.0
            && let Some(last) = managed.last()
            && (is_swap_active(&last.path) || args.dry_run)
        {
            info!(
                "low pressure and low swap usage ({:.1}%), removing swap file",
                swap_usage_pct
            );
            if let Err(e) = remove_swap_file(&last.path, args.dry_run) {
                error!("failed to remove swap file: {}", e);
            }
        }
    }

    Ok(())
}

fn check_dependencies() {
    let binaries = ["fallocate", "mkswap", "swapon", "swapoff"];
    let mut missing = Vec::new();

    for bin in &binaries {
        let found = Command::new("which")
            .arg(bin)
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !found {
            missing.push(*bin);
        }
    }

    if !missing.is_empty() {
        error!(
            "required binaries not found: {} (install util-linux)",
            missing.join(", ")
        );
        std::process::exit(1);
    }
}

fn cleanup_on_exit(args: &Args) {
    if args.dry_run {
        info!("[dry-run] would clean up managed swap files on exit");
        return;
    }

    let managed = find_managed_swaps(&args.swap_dir);
    for swap in &managed {
        if is_swap_active(&swap.path) {
            info!("cleaning up swap file on exit: {}", swap.path.display());
            if let Err(e) = remove_swap_file(&swap.path, false) {
                warn!("failed to clean up {}: {}", swap.path.display(), e);
            }
        }
    }
}
