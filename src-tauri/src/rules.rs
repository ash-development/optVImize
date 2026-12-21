//! Rules engine: turns measurements into plain-language findings.
//! Every finding says how sure it is:
//!   measured = read directly from this PC or a capture
//!   likely   = well-established advice, effect size varies
//!   check    = worth testing, we cannot tell from here

use serde_json::{json, Value};

fn finding(id: &str, sev: &str, cat: &str, title: &str, why: &str, fix: &[&str], conf: &str) -> Value {
    json!({ "id": id, "severity": sev, "category": cat, "title": title, "why": why, "fix": fix, "confidence": conf, "changes": [] })
}

fn sev_rank(s: &str) -> u8 {
    match s {
        "high" => 0,
        "medium" => 1,
        "low" => 2,
        "info" => 3,
        _ => 4,
    }
}

fn f(v: &Value, k: &str) -> Option<f64> {
    v.get(k).and_then(|x| x.as_f64())
}

fn xmp_name(board_maker: &str, cpu_vendor: &str) -> String {
    let m = board_maker.to_lowercase();
    if cpu_vendor == "amd" {
        if m.contains("asus") {
            "DOCP (or EXPO on newer boards)".into()
        } else if m.contains("msi") || m.contains("asrock") {
            "A-XMP (or EXPO on newer boards)".into()
        } else if m.contains("gigabyte") {
            "XMP (labelled DOCP or EXPO on some boards)".into()
        } else {
            "XMP / DOCP / EXPO".into()
        }
    } else {
        "XMP".into()
    }
}

pub fn evaluate(sys: &Value, captures: &[Value], games: &[Value]) -> Vec<Value> {
    let mut out: Vec<Value> = vec![];
    let vendor = sys["cpu"]["vendor"].as_str().unwrap_or("unknown");
    let board_maker = sys["board_maker"].as_str().unwrap_or("");

    // ---------------------------------------------------------------- RAM
    let mods = sys["ram"]["modules"].as_array().cloned().unwrap_or_default();
    if !mods.is_empty() {
        let slow: Vec<&Value> = mods
            .iter()
            .filter(|m| {
                let r = f(m, "rated_mts").unwrap_or(0.0);
                let c = f(m, "running_mts").unwrap_or(0.0);
                r > 0.0 && c > 0.0 && c < r * 0.95
            })
            .collect();
        if !slow.is_empty() {
            let rated = f(slow[0], "rated_mts").unwrap_or(0.0);
            let run = f(slow[0], "running_mts").unwrap_or(0.0);
            let profile = xmp_name(board_maker, vendor);
            out.push(finding(
                "ram-speed",
                "high",
                "Memory",
                &format!("Your RAM runs at {run:.0} MT/s but is rated for {rated:.0} MT/s"),
                "Memory ships running at a slow default until you enable its speed profile in the BIOS. On Ryzen especially, slow RAM directly lowers the frame rate in CPU-heavy games.",
                &[
                    "Restart and enter the BIOS (usually Del or F2 while the PC starts).",
                    &format!("Find the memory profile setting and enable {profile}. On many boards it is on the main Tweaker/AI Tweaker/OC page."),
                    "Save and exit, then press Scan again here to confirm the new speed.",
                    "If the PC won't start or crashes, drop one step (for example 2933) instead of going back to the slow default.",
                ],
                "measured",
            ));
        } else if mods.iter().all(|m| f(m, "rated_mts").unwrap_or(0.0) > 0.0) {
            let r = f(&mods[0], "running_mts").unwrap_or(0.0);
            out.push(finding(
                "ram-ok",
                "good",
                "Memory",
                &format!("RAM is running at its rated speed ({r:.0} MT/s)"),
                "Nothing to do here.",
                &[],
                "measured",
            ));
        }

        let mut parts: Vec<String> = mods.iter().filter_map(|m| m["part"].as_str().map(|s| s.to_string())).collect();
        parts.sort();
        parts.dedup();
        if parts.len() > 1 {
            out.push(finding(
                "ram-mixed",
                // Working fine at the rated speed is a smaller concern than a failing setup.
                if slow.is_empty() { "low" } else { "medium" },
                "Memory",
                "You are using memory sticks from different kits",
                &format!("{} different part numbers are installed. Mixed kits often can't hold their full rated speed or timings together and are the usual cause of random crashes after enabling a memory profile.", parts.len()),
                &[
                    "Run a memory stress test (Windows Memory Diagnostic, or MemTest86 from a USB stick) for a few passes after any BIOS memory change.",
                    "If errors appear, lower the memory speed one step or loosen timings in the BIOS.",
                    "Long term, matching all sticks from a single kit is the reliable fix.",
                ],
                "likely",
            ));
        }
        match mods.len() {
            1 => out.push(finding(
                "ram-single",
                "high",
                "Memory",
                "Only one memory stick is installed (single channel)",
                "A single stick uses one memory channel. Two matching sticks in the right slots roughly doubles memory bandwidth, which helps most in CPU-bound games.",
                &["Add a second matching stick, in the slots your motherboard manual labels for dual channel (often slots 2 and 4)."],
                "likely",
            )),
            3 => out.push(finding(
                "ram-three",
                "low",
                "Memory",
                "Three sticks make the two memory channels unbalanced",
                "One channel carries twice the memory of the other. It works, but dual-channel speed applies only to the matched part, and three sticks put more stress on the memory controller.",
                &["If stability or speed is a problem, two sticks of the same kit in the dual-channel slots is the cleanest setup."],
                "likely",
            )),
            _ => {}
        }
    }

    // ---------------------------------------------------------- Windows
    let plan = sys["power_plan"].as_str().unwrap_or("").to_lowercase();
    if plan.contains("saver") {
        out.push(finding(
            "power-plan",
            "medium",
            "Windows",
            "Windows is on the Power saver plan",
            "Power saver limits how fast the CPU can clock up, which lowers frame rate.",
            &["Settings > System > Power & battery > Power mode > Best performance (or choose Balanced / High performance in Control Panel)."],
            "measured",
        ));
    }

    // Environment facts come from the newest capture that has them.
    let env = captures.iter().find_map(|c| {
        let e = &c["env"];
        if e["resizable_bar"].as_str().map(|s| !s.is_empty()).unwrap_or(false) {
            Some(e.clone())
        } else {
            None
        }
    });
    if let Some(e) = &env {
        let rb = e["resizable_bar"].as_str().unwrap_or("");
        if rb.to_lowercase().contains("disabled") {
            let gpu = sys["gpus"][0]["name"].as_str().unwrap_or("");
            let nv = gpu.to_uppercase().contains("RTX") || gpu.to_uppercase().contains("RX");
            if nv {
                out.push(finding(
                    "rebar",
                    "medium",
                    "BIOS",
                    "Resizable BAR is turned off",
                    "Resizable BAR lets the CPU access all of the graphics card's memory at once. It is off by default on many boards. It can give a small to moderate gain in some games and costs nothing.",
                    &[
                        "Enter the BIOS and enable Above 4G Decoding, then Re-Size BAR Support (these are often under Settings > IO Ports or Advanced > PCI). Some boards need CSM disabled first.",
                        "Save, boot, then check NVIDIA Control Panel > System Information for \"Resizable BAR: Yes\" (or AMD Software for Smart Access Memory).",
                        "Your graphics card also needs support for it. RTX 30 and newer, RX 6000 and newer qualify; a driver or BIOS update may be needed on older cards.",
                    ],
                    "likely",
                ));
            }
        }
        let pm = e["presentation"].as_str().unwrap_or("").to_lowercase();
        if pm.contains("composed") {
            out.push(finding(
                "presentation",
                "medium",
                "Windows",
                "The game is being composed by Windows instead of presented directly",
                "Composed presentation adds latency and can cost frames. Direct (Independent Flip) presentation avoids that.",
                &["Run the game in fullscreen or borderless fullscreen, and close overlays that sit on top of the game."],
                "measured",
            ));
        }
        if e["game_mode"].as_str().unwrap_or("").to_lowercase().contains("disabled") {
            out.push(finding(
                "gamemode",
                "low",
                "Windows",
                "Windows Game Mode is off",
                "Game Mode keeps background tasks from interrupting a game. It is on by default and rarely hurts.",
                &["Settings > Gaming > Game Mode > On."],
                "likely",
            ));
        }
    }

    // ------------------------------------------------------- Capture analysis
    let cap = captures
        .iter()
        .find(|c| f(c, "seconds").unwrap_or(0.0) >= 30.0)
        .or_else(|| captures.first());

    let vram_total_gb = sys["nvidia"]["vram_mb"].as_f64().map(|m| m / 1024.0);
    let mut verdict = "unknown";
    if let Some(c) = cap {
        let avg = f(c, "avg_fps").unwrap_or(0.0);
        let low1 = f(c, "low1_fps").unwrap_or(0.0);
        let over50 = f(c, "pct_over_50ms").unwrap_or(0.0);
        let gpu = f(c, "gpu_load");
        let cpu_thread = f(c, "cpu_max_thread");
        let basis = format!("Based on your capture \"{}\" ({:.0} s).", c["file"].as_str().unwrap_or(""), f(c, "seconds").unwrap_or(0.0));

        let gpu_hi = gpu.map(|g| g >= 90.0).unwrap_or(false);
        let gpu_near = gpu.map(|g| g >= 80.0).unwrap_or(false);
        let cpu_hi = cpu_thread.map(|t| t >= 90.0).unwrap_or(false);
        verdict = if gpu_hi && !cpu_hi {
            "gpu"
        } else if (gpu_near && cpu_hi) || (gpu_hi && cpu_hi) {
            "both"
        } else if cpu_hi {
            "cpu"
        } else if gpu.is_some() {
            "other"
        } else {
            "unknown"
        };

        match verdict {
            "gpu" => out.push(finding(
                "bound-gpu",
                "info",
                "Performance",
                &format!("The graphics card is the limit ({:.0}% busy)", gpu.unwrap_or(0.0)),
                &format!("{basis} When the GPU is saturated, only settings that reduce GPU work raise the frame rate. Faster RAM or lowering CPU settings won't."),
                &["Lower the upscaling mode, ray tracing, shadows or effects. See the game-specific suggestions below."],
                "measured",
            )),
            "both" => out.push(finding(
                "bound-both",
                "info",
                "Performance",
                &format!("Both the CPU and the graphics card are close to their limit (busiest thread {:.0}%, GPU {:.0}%)", cpu_thread.unwrap_or(0.0), gpu.unwrap_or(0.0)),
                &format!("{basis} Neither side has much room left, so a gain on one side moves the limit to the other. Expect a smaller improvement from each single change, and make both kinds of change."),
                &["Lower a GPU setting (upscaling mode, ray tracing) and a CPU setting (crowd, traffic, draw distance) together, then capture the same spot again."],
                "measured",
            )),
            "cpu" => out.push(finding(
                "bound-cpu",
                "info",
                "Performance",
                &format!("The CPU is the limit (busiest thread {:.0}%, GPU {:.0}%)", cpu_thread.unwrap_or(0.0), gpu.unwrap_or(0.0)),
                &format!("{basis} The graphics card is waiting on the CPU. Lowering resolution or the upscaling mode won't help; reducing world density and draw distance, and faster memory, will."),
                &["Lower crowd, traffic and draw-distance settings. Make sure RAM runs at its rated speed (see Memory above)."],
                "measured",
            )),
            "other" => out.push(finding(
                "bound-none",
                "info",
                "Performance",
                "Neither the CPU nor the GPU is fully used in this capture",
                &format!("{basis} That usually means a frame cap, V-Sync, or a waiting/streaming stall is holding the frame rate down."),
                &["Check the frame cap and V-Sync settings, and look for stutter spikes rather than average frame rate."],
                "measured",
            )),
            _ => {}
        }

        if over50 >= 5.0 {
            out.push(finding(
                "stutter-high",
                "high",
                "Performance",
                &format!("{over50:.1}% of frames take 50 ms or longer"),
                &format!("{basis} That is heavy stutter: a frame that slow is felt as a hitch."),
                &["Work on the limit shown above first, then re-capture. Memory speed and shader preparation are the next things to check."],
                "measured",
            ));
        } else if over50 >= 1.0 {
            out.push(finding(
                "stutter-some",
                "medium",
                "Performance",
                &format!("{over50:.1}% of frames take 50 ms or longer"),
                &format!("{basis} Occasional hitches remain even though the average looks fine."),
                &["Make sure shaders are fully prepared before a long play session, then capture again."],
                "measured",
            ));
        } else if avg > 0.0 {
            out.push(finding(
                "stutter-ok",
                "good",
                "Performance",
                "Almost no long frames in this capture",
                &format!("{basis} Under 1% of frames took 50 ms or longer."),
                &[],
                "measured",
            ));
        }
        if avg > 0.0 && low1 / avg < 0.3 {
            out.push(finding(
                "lows-spiky",
                "medium",
                "Performance",
                &format!("1% lows ({low1:.0} fps) are far below the average ({avg:.0} fps)"),
                &format!("{basis} Large gaps like this are felt as uneven pacing, even when the average looks smooth."),
                &["Look for the moments in the capture where frame time spikes; they point to streaming, shader compilation or CPU spikes."],
                "measured",
            ));
        }

        if let (Some(used), Some(total)) = (f(c, "vram_gb"), vram_total_gb) {
            let ratio = used / total;
            if ratio >= 0.9 {
                out.push(finding(
                    "vram-full",
                    "high",
                    "Graphics memory",
                    &format!("Video memory is nearly full ({used:.1} of {total:.1} GB)"),
                    &format!("{basis} When VRAM fills, textures spill into system memory and cause hitches."),
                    &["Lower texture quality, or close other programs that use the GPU (browsers, overlays, capture tools)."],
                    "measured",
                ));
            } else if ratio >= 0.8 {
                out.push(finding(
                    "vram-high",
                    "low",
                    "Graphics memory",
                    &format!("Video memory use is high ({used:.1} of {total:.1} GB)"),
                    &format!("{basis} Raising texture quality further could push it over the limit."),
                    &["Leave texture quality where it is."],
                    "measured",
                ));
            }
        }

        let limit = sys["nvidia"]["power_limit_w"].as_f64().unwrap_or(0.0);
        if let (Some(p), true) = (f(c, "gpu_power_w"), limit > 0.0) {
            if p >= limit * 0.97 {
                out.push(finding(
                    "gpu-power",
                    "low",
                    "Graphics card",
                    "The graphics card is running at its power limit",
                    &format!("{basis} Average draw {p:.0} W against a {limit:.0} W limit."),
                    &["Normal under heavy load. Good airflow keeps clocks from dropping."],
                    "measured",
                ));
            }
        }
        if let Some(t) = f(c, "gpu_temp") {
            if t >= 83.0 {
                out.push(finding(
                    "gpu-hot",
                    "medium",
                    "Graphics card",
                    &format!("The graphics card averaged {t:.0}°C"),
                    &format!("{basis} Above about 83°C most cards reduce clocks to stay safe."),
                    &["Check case airflow and dust, and consider a more aggressive fan curve."],
                    "measured",
                ));
            }
        }
        if let Some(t) = f(c, "cpu_clock_mhz") {
            let _ = t; // reserved for boost analysis
        }
    }

    // ------------------------------------------------------ Per-game advice
    for g in games {
        let profile = &g["profile"];
        let settings = &g["settings"];
        let knobs = profile["knobs"].as_object().cloned().unwrap_or_default();
        let path = g["path"].as_str().unwrap_or("");
        let process = profile["process"].as_str().unwrap_or("");
        let gname = g["name"].as_str().unwrap_or("the game");

        // Frame generation changes how to read capture numbers.
        if let Some(fg) = settings["frame_generation"].as_str() {
            if fg != "off" {
                out.push(finding(
                    "fg-note",
                    "info",
                    gname,
                    &format!("Frame generation is on ({fg}), so captured fps includes generated frames"),
                    "Frame generation inserts extra frames. The real, simulated frame rate is the captured number divided by the multiplier, and responsiveness follows the real one.",
                    &[],
                    "measured",
                ));
            }
        }

        let (want, label): (&[&str], &str) = match verdict {
            "gpu" => (&["gpu"], "the graphics card is the limit"),
            "cpu" => (&["cpu"], "the CPU is the limit"),
            "both" => (&["gpu", "cpu"], "the CPU and the graphics card are both near their limit"),
            _ => (&[], ""),
        };
        let vram_full = cap
            .and_then(|c| f(c, "vram_gb"))
            .zip(vram_total_gb)
            .map(|(u, t)| u / t >= 0.9)
            .unwrap_or(false);

        for (key, knob) in &knobs {
            let cost: Vec<&str> = knob["cost"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
            let levels: Vec<&str> = knob["levels"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
            let verified: Vec<&str> = knob["verified"].as_array().into_iter().flatten().filter_map(|x| x.as_str()).collect();
            let Some(cur) = settings[key].as_str() else { continue };
            let Some(idx) = levels.iter().position(|l| *l == cur) else { continue };
            let label_k = knob["label"].as_str().unwrap_or(key);
            let hint = knob["hint"].as_str().unwrap_or("");

            let relevant = want.iter().any(|w| cost.contains(w)) || (vram_full && cost.contains(&"vram"));
            if !relevant || idx + 1 >= levels.len() {
                continue;
            }
            let target = levels[idx + 1];
            let can_apply = verified.contains(&target);
            let why = if vram_full && cost.contains(&"vram") {
                "Video memory is nearly full.".to_string()
            } else {
                format!("Your capture shows {label}.")
            };
            let mut fd = finding(
                &format!("game-{}-{}", g["id"].as_str().unwrap_or(""), key),
                "medium",
                gname,
                &format!("{label_k}: try \"{target}\" (now \"{cur}\")"),
                &format!("{why} {hint}"),
                &[if can_apply {
                    "Click Apply (the game must be closed). A backup of your settings is made first."
                } else {
                    "Change this in the game's launcher. This tool hasn't confirmed that exact value is accepted, so it won't write it for you."
                }],
                "check",
            );
            if can_apply {
                fd["changes"] = json!([{ "path": path, "process": process, "key": key, "value": target, "from": cur }]);
            }
            out.push(fd);
        }

        if verdict == "gpu" || verdict == "both" {
            out.push(finding(
                "game-gpu-extra",
                "medium",
                gname,
                "Also try lowering ray tracing and shadow quality",
                "These are usually the heaviest GPU features and aren't stored in the settings file this tool can read, so it can't tell their current state.",
                &["In the launcher, switch ray tracing to a lower setting or off, then capture the same spot again to compare."],
                "check",
            ));
        }
    }

    out.sort_by_key(|v| sev_rank(v["severity"].as_str().unwrap_or("info")));
    out
}
