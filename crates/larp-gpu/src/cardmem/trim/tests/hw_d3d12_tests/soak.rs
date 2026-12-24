//! A texture round trip with real DXGI accounting and simulated streaming demand.
//! Uses its own device so the memory test can also run without enhanced barriers.
use super::*;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
use windows::Win32::Graphics::Dxgi::*;
use windows::core::Interface;

struct ColdTextures(Vec<Option<ID3D12Resource>>);

const SIDE: u32 = 1024;
const BYTES: u64 = 4 * MIB;
// More than one critical batch, including an incomplete final batch.
const COUNT: usize = 80;

impl Sources for ColdTextures {
    fn now(&self) -> u64 {
        moment(10000, 10000)
    }

    fn offer(&mut self, _: u64, _: u64, out: &mut Vec<Candidate>) {
        for (i, resource) in self.0.iter().enumerate() {
            if resource.is_some() {
                out.push(Candidate {
                    kind: Kind::Texture,
                    key: [i as u64, 0],
                    used: moment(100, 100),
                    bytes: BYTES,
                    held: false,
                    back: false,
                });
            }
        }
    }

    fn let_go(&mut self, kind: Kind, chosen: &[Candidate]) -> Gone {
        assert_eq!(kind, Kind::Texture);
        // upload_and_readback_2d has already waited for the only submission.
        // These test objects never went through the runtime's global queue.
        let mut gone = Gone::none();
        for c in chosen {
            drop(self.0[c.key[0] as usize].take().unwrap());
            gone.objects += 1;
            gone.bytes += c.bytes;
        }
        gone
    }
}

#[test]
#[ignore = "requires a hardware D3D12 device, runs 30 minutes by default"]
fn d3d12_streaming_soak() {
    let seconds = std::env::var("LARP_SOAK_SECONDS").map_or(1800, |s| s.parse::<u64>().unwrap());
    assert!(seconds > 0);
    // SAFETY: enumeration and feature queries use live COM objects and typed outputs.
    let factory: IDXGIFactory1 = unsafe { CreateDXGIFactory1() }.unwrap();
    let (adapter, desc) = (0..)
        .map_while(|i| unsafe { factory.EnumAdapters1(i) }.ok())
        .filter_map(|a| Some((a.clone(), unsafe { a.GetDesc1() }.ok()?)))
        .filter(|(_, d)| d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 == 0)
        .max_by_key(|(_, d)| d.DedicatedVideoMemory)
        .expect("no hardware adapter");
    let adapter: IDXGIAdapter3 = adapter.cast().unwrap();
    let mut device: Option<ID3D12Device> = None;
    unsafe { D3D12CreateDevice(&adapter, D3D_FEATURE_LEVEL_11_0, &mut device) }.unwrap();
    let device = device.unwrap();
    let mut exec = GpuExec::new(&device);
    let sample = || {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        unsafe { adapter.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut info) }
            .unwrap();
        info
    };
    let baseline = sample();
    let name = String::from_utf16_lossy(&desc.Description);
    println!(
        "adapter={} dedicated_mib={} baseline_mib={} duration_s={seconds}",
        name.trim_end_matches('\0'),
        desc.DedicatedVideoMemory >> 20,
        baseline.CurrentUsage >> 20
    );
    let mut state = State::new();
    let mut peak = 0;
    let mut min_budget = u64::MAX;
    let mut cycles = 0u64;
    let start = Instant::now();
    let mut report = 0;
    loop {
        let before = sample();
        assert!(
            before.Budget.saturating_sub(before.CurrentUsage) >= COUNT as u64 * BYTES + 512 * MIB,
            "insufficient DXGI headroom"
        );
        let mut textures = ColdTextures(Vec::with_capacity(COUNT));
        for i in 0..COUNT {
            let (tex, footprint, total) = make_default_texture_2d(&device, SIDE);
            assert_eq!(total, BYTES);
            if i == cycles as usize % COUNT {
                let pattern: Vec<_> = (0..total).map(|n| (n ^ cycles ^ (n >> 12)) as u8).collect();
                let result =
                    upload_and_readback_2d(&device, &mut exec, &tex, &footprint, total, &pattern);
                assert!(result == pattern, "texture mismatch in cycle {cycles}");
            }
            textures.0.push(Some(tex));
        }
        let loaded = sample();
        peak = peak.max(loaded.CurrentUsage);
        min_budget = min_budget.min(loaded.Budget);
        assert!(loaded.CurrentUsage <= loaded.Budget);
        // Exercise pre-budget eviction without filling the user's actual GPU.
        let load = Load {
            used: 7200 * MIB,
            kept: 0,
            budget: 7680 * MIB,
        };
        let mut left = COUNT;
        while left != 0 {
            let tick = step(&mut state, Some(load), &mut textures, true, 0);
            assert_eq!(tick.tier, Some(Tier::Critical));
            let batch = left.min(Tier::Critical.pass().most);
            assert_eq!(tick.total_objects(), batch as u64);
            left -= batch;
        }
        assert!(textures.0.iter().all(Option::is_none));
        unsafe { device.GetDeviceRemovedReason() }.unwrap();
        cycles += 1;
        let elapsed = start.elapsed().as_secs();
        if elapsed >= report || elapsed >= seconds {
            let after = sample();
            println!(
                "seconds={elapsed} cycles={cycles} min_budget_mib={} peak_mib={} after_mib={} trimmed_mib={} readbacks={cycles}",
                min_budget >> 20,
                peak >> 20,
                after.CurrentUsage >> 20,
                cycles * COUNT as u64 * BYTES >> 20
            );
            report = elapsed + 60;
        }
        if elapsed >= seconds {
            break;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
    assert!(
        peak >= baseline.CurrentUsage + COUNT as u64 * BYTES / 2,
        "local VRAM increase was not observable"
    );
    for _ in 0..40 {
        if sample().CurrentUsage <= baseline.CurrentUsage + 32 * MIB {
            return;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("VRAM did not return within 32 MiB of baseline");
}
