//! Read-only hardware inventory. Everything here only *reads* system state.

use serde_json::{json, Value};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::process::CommandExt;

pub fn run(cmd: &str, args: &[&str]) -> Option<String> {
    let mut c = Command::new(cmd);
    c.args(args);
    #[cfg(windows)]
    c.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    let o = c.output().ok()?;
    if !o.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&o.stdout).to_string())
}

/// Fixed, read-only query. No user input is ever interpolated into it.
const PS_INVENTORY: &str = r#"
$ErrorActionPreference='SilentlyContinue'
[Console]::OutputEncoding=[System.Text.Encoding]::UTF8
$o=[ordered]@{}
$o.cpu=@(Get-CimInstance Win32_Processor | Select-Object Name,NumberOfCores,NumberOfLogicalProcessors,MaxClockSpeed,Manufacturer)
$o.gpu=@(Get-CimInstance Win32_VideoController | Select-Object Name,DriverVersion,CurrentRefreshRate,CurrentHorizontalResolution,CurrentVerticalResolution,ConfigManagerErrorCode)
$o.ram=@(Get-CimInstance Win32_PhysicalMemory | Select-Object DeviceLocator,BankLabel,Capacity,Speed,ConfiguredClockSpeed,Manufacturer,PartNumber,ConfiguredVoltage,SMBIOSMemoryType)
$o.board=@(Get-CimInstance Win32_BaseBoard | Select-Object Manufacturer,Product)
$o.bios=@(Get-CimInstance Win32_BIOS | Select-Object SMBIOSBIOSVersion,ReleaseDate)
$o.os=@(Get-CimInstance Win32_OperatingSystem | Select-Object Caption,BuildNumber)
$o.power=(powercfg /getactivescheme | Out-String).Trim()
$o | ConvertTo-Json -Depth 4 -Compress
"#;

fn arr(v: &Value, k: &str) -> Vec<Value> {
    match v.get(k) {
        Some(Value::Array(a)) => a.clone(),
        Some(Value::Null) | None => vec![],
        Some(o) => vec![o.clone()],
    }
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").trim().to_string()
}

fn n(v: &Value, k: &str) -> f64 {
    v.get(k).and_then(|x| x.as_f64()).unwrap_or(0.0)
}

/// "RTX 3060" -> Some(30); "RTX 4090" -> Some(40); "GTX 1660" -> None.
pub fn rtx_generation(name: &str) -> Option<u32> {
    let up = name.to_uppercase();
    let i = up.find("RTX ")?;
    let digits: String = up[i + 4..].chars().take_while(|c| c.is_ascii_digit()).collect();
    let num: u32 = digits.parse().ok()?;
    if num >= 1000 {
        Some(num / 100)
    } else {
        None
    }
}

pub fn collect() -> Value {
    let raw = run(
        "powershell",
        &["-NoProfile", "-NonInteractive", "-Command", PS_INVENTORY],
    );
    let v: Value = raw
        .and_then(|t| serde_json::from_str(t.trim()).ok())
        .unwrap_or_else(|| json!({}));

    let cpus = arr(&v, "cpu");
    let cpu = cpus.first().cloned().unwrap_or(json!({}));
    let cpu_name = s(&cpu, "Name");
    let cpu_maker = s(&cpu, "Manufacturer");
    let cpu_vendor = if cpu_maker.to_lowercase().contains("amd") || cpu_name.contains("AMD") {
        "amd"
    } else if cpu_maker.to_lowercase().contains("intel") || cpu_name.contains("Intel") {
        "intel"
    } else {
        "unknown"
    };

    // GPUs: keep only working adapters; list broken or virtual ones separately.
    let mut gpus = vec![];
    let mut ignored = vec![];
    for g in arr(&v, "gpu") {
        let name = s(&g, "Name");
        let broken = n(&g, "ConfigManagerErrorCode") != 0.0;
        let virt = ["virtual", "parsec", "basic render", "remote", "mobile monitor"]
            .iter()
            .any(|w| name.to_lowercase().contains(w));
        if broken || virt {
            ignored.push(name);
        } else {
            gpus.push(json!({
                "rtx_gen": rtx_generation(&name),
                "name": name,
                "driver": s(&g, "DriverVersion"),
                "refresh_hz": n(&g, "CurrentRefreshRate"),
                "width": n(&g, "CurrentHorizontalResolution"),
                "height": n(&g, "CurrentVerticalResolution"),
            }));
        }
    }

    let mut mods = vec![];
    let mut total_bytes = 0.0;
    for m in arr(&v, "ram") {
        let cap = n(&m, "Capacity");
        total_bytes += cap;
        mods.push(json!({
            "slot": format!("{} {}", s(&m, "BankLabel"), s(&m, "DeviceLocator")).trim().to_string(),
            "gb": (cap / 1_073_741_824.0).round(),
            "rated_mts": n(&m, "Speed"),
            "running_mts": n(&m, "ConfiguredClockSpeed"),
            "maker": s(&m, "Manufacturer"),
            "part": s(&m, "PartNumber"),
            "volt_mv": n(&m, "ConfiguredVoltage"),
            "ddr": match n(&m, "SMBIOSMemoryType") as u32 { 26 => "DDR4", 34 => "DDR5", 24 => "DDR3", _ => "" },
        }));
    }

    let board = arr(&v, "board").first().cloned().unwrap_or(json!({}));
    let bios = arr(&v, "bios").first().cloned().unwrap_or(json!({}));
    let os = arr(&v, "os").first().cloned().unwrap_or(json!({}));

    // Power plan name looks like: "Power Scheme GUID: ...  (Balanced)"
    let power_raw = v.get("power").and_then(|x| x.as_str()).unwrap_or("");
    let power_plan = power_raw
        .rsplit('(')
        .next()
        .map(|t| t.trim_end_matches(')').chars().filter(|c| c.is_ascii()).collect::<String>().trim().to_string())
        .unwrap_or_default();

    // NVIDIA extras: real VRAM size and power limit (AdapterRAM is capped at 4 GB).
    let nvidia = run(
        "nvidia-smi",
        &[
            "--query-gpu=name,driver_version,memory.total,power.limit,clocks.max.graphics",
            "--format=csv,noheader,nounits",
        ],
    )
    .and_then(|t| {
        let line = t.lines().next()?.to_string();
        let p: Vec<String> = line.split(',').map(|x| x.trim().to_string()).collect();
        if p.len() < 5 {
            return None;
        }
        Some(json!({
            "name": p[0], "driver": p[1],
            "vram_mb": p[2].parse::<f64>().unwrap_or(0.0),
            "power_limit_w": p[3].parse::<f64>().unwrap_or(0.0),
            "max_clock_mhz": p[4].parse::<f64>().unwrap_or(0.0),
        }))
    });

    json!({
        "cpu": {
            "name": cpu_name, "vendor": cpu_vendor,
            "cores": n(&cpu, "NumberOfCores"), "threads": n(&cpu, "NumberOfLogicalProcessors"),
        },
        "gpus": gpus,
        "ignored_adapters": ignored,
        "nvidia": nvidia,
        "ram": { "total_gb": (total_bytes / 1_073_741_824.0 * 10.0).round() / 10.0, "modules": mods },
        "board": format!("{} {}", s(&board, "Manufacturer"), s(&board, "Product")).trim().to_string(),
        "board_maker": s(&board, "Manufacturer"),
        "bios": s(&bios, "SMBIOSBIOSVersion"),
        "os": format!("{} (build {})", s(&os, "Caption"), s(&os, "BuildNumber")),
        "power_plan": power_plan,
    })
}
