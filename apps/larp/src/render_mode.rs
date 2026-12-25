//! Session-only comparison presets. Publish them before any startup probes,
//! including the launcher handoff and the frame generation device choice.
use larp_gpu::dlss;

#[derive(Debug, Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum RenderMode {
    /// Request 1:1 title rendering and disable host upscaling.
    Accurate,
    /// Use a supported DLSS, FSR or XeSS backend at Quality.
    Performance,
}

fn preferred(request: Option<&str>, vendor: Option<u32>) -> &'static str {
    match request {
        Some("dlss" | "dlss-rr" | "1" | "5") => "dlss",
        Some("fsr" | "2") => "fsr",
        Some("xess" | "4") => "xess",
        _ => match vendor {
            Some(0x10de) => "dlss",
            Some(0x8086) => "xess",
            _ => "fsr",
        },
    }
}

/// Leave the usual live-switching path unchanged outside Performance mode.
pub(crate) fn probe_order(performance: bool, request: &str) -> &'static [u32] {
    use dlss::{DITTO, DLSS, FSR, XESS};
    match (performance, request) {
        (false, _) => &[DLSS, FSR, DITTO, XESS],
        (true, "xess") => &[XESS, FSR, DLSS],
        (true, "fsr") => &[FSR, XESS, DLSS],
        (true, _) => &[DLSS, FSR, XESS],
    }
}

impl RenderMode {
    pub(crate) fn install(self) -> Vec<&'static str> {
        let mut pins = Vec::new();
        let mut pin = |name: &'static str, value: &str| {
            larp_hle::settings::record_override(name);
            // SAFETY: called during single-threaded startup, before mods or workers.
            unsafe { std::env::set_var(name, value) };
            pins.push(name);
        };
        for (name, value) in [
            ("LARP_FRAME_GENERATION", "off"),
            ("LARP_XESS_FG", "0"),
            ("LARP_FRAME_WARP", "off"),
            ("LARP_FRAME_WARP_WITH_FG", "0"),
            ("LARP_MFG_UNLOCKER", "0"),
            ("LARP_DLSS_RR", "0"),
            ("LARP_RR_RAW", "0"),
            ("LARP_DLSS_NR", "0"),
        ] {
            pin(name, value);
        }
        match self {
            Self::Accurate => {
                pin("LARP_UPSCALER", "off");
                pin("LARP_UPSCALER_SCALE", "native");
                // The title's own TAA path has an independent scale setting.
                pin("LARP_TITLE_SCALE", "1/1");
                println!("render         Accurate, requesting 1:1 title rendering, host upscaling and FG off");
            }
            Self::Performance => {
                let request = std::env::var("LARP_UPSCALER").ok();
                let vendor = larp_gpu::sysprobe::adapter_info().map(|(vendor, _)| vendor);
                let upscaler = preferred(request.as_deref(), vendor);
                pin("LARP_UPSCALER", upscaler);
                pin("LARP_UPSCALER_SCALE", "quality");
                println!("render         Performance, requesting {upscaler} Quality, FG off");
            }
        }
        pins
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn render_mode_cli_and_backend_priority() {
        for (arg, mode) in [("accurate", RenderMode::Accurate), ("performance", RenderMode::Performance)] {
            let cli = crate::Cli::try_parse_from(["larp", "run", "title.exe", "--render-mode", arg]).unwrap();
            assert!(matches!(cli.command, crate::Command::Run { render_mode: Some(m), .. } if m == mode));
        }
        assert!(crate::Cli::try_parse_from(["larp", "run", "title.exe", "--render-mode", "other"]).is_err());
        assert_eq!(preferred(None, Some(0x10de)), "dlss");
        assert_eq!(preferred(None, Some(0x8086)), "xess");
        assert_eq!(preferred(Some("off"), Some(0x1002)), "fsr");
        assert_eq!(preferred(Some("fsr"), Some(0x10de)), "fsr");
        for (request, first) in [("dlss", dlss::DLSS), ("fsr", dlss::FSR), ("xess", dlss::XESS)] {
            let order = probe_order(true, request);
            assert_eq!(order[0], first);
            assert_eq!(order.len(), 3);
            assert!([dlss::DLSS, dlss::FSR, dlss::XESS].iter().all(|k| order.contains(k)));
        }
        assert_eq!(probe_order(false, "fsr"), [dlss::DLSS, dlss::FSR, dlss::DITTO, dlss::XESS]);
    }
}
