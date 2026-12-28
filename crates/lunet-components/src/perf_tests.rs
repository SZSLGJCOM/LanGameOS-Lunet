use crate::perf::{self, Reading, Sample};
use crate::test_fixtures::write;
use crate::tests::scratch;

#[test]
fn perf_parsers_read_proc_and_kgsl_formats() {
    assert_eq!(
        perf::frames_from_status("id=3 route=Local state=Running fallback=None running frames=120"),
        Some(120)
    );
    assert_eq!(perf::frames_from_status("starting guest"), None);
    assert_eq!(
        perf::dmabuf_from_status(
            "running frames=120 dmabuf=90 replaced=2 refresh_mhz=120000 path=A-cpu"
        ),
        Some(90)
    );
    assert_eq!(perf::dmabuf_from_status("running frames=120"), None);
    let timed = "running frames=120 dmabuf=90 replaced=2 refresh_mhz=120000 path=A-cpu copy_us=450000 present_us=220000 fw=1080 fh=2400";
    assert_eq!(perf::replaced_from_status(timed), Some(2));
    assert_eq!(perf::copy_us_from_status(timed), Some(450_000));
    assert_eq!(perf::present_us_from_status(timed), Some(220_000));
    assert_eq!(perf::fw_from_status(timed), Some(1080));
    assert_eq!(perf::fh_from_status(timed), Some(2400));
    assert_eq!(perf::copy_us_from_status("running frames=120"), None);
    let stat =
        "1234 (my (odd) proc) S 1 1234 1234 0 -1 4194560 100 0 0 0 250 50 3 4 20 0 12 0 100 0 0";
    assert_eq!(perf::proc_stat_ticks(stat), Some(300));
    assert_eq!(perf::proc_stat_ticks("garbage"), None);
    assert_eq!(perf::parse_busy_percentage("37 %\n"), Some(37));
    assert_eq!(perf::parse_busy_percentage("101"), None);
    assert_eq!(
        perf::parse_gpubusy("  2500   10000 \n"),
        Some((2500, 10000))
    );
    assert_eq!(perf::parse_gpubusy("5 1"), None);
}

#[test]
fn perf_sample_reads_a_fake_proc_and_sys_tree() {
    let proc_root = scratch();
    let sys_root = scratch();
    write(
        &proc_root.join("1/stat"),
        "1 (a) S 0 0 0 0 0 0 0 0 0 0 10 5 0 0 0",
    );
    write(
        &proc_root.join("22/stat"),
        "22 (b c) R 0 0 0 0 0 0 0 0 0 0 20 5 0 0 0",
    );
    write(
        &proc_root.join("self/stat"),
        "99 (dup) R 0 0 0 0 0 0 0 0 0 0 999 999 0 0 0",
    );
    write(&sys_root.join("class/kgsl/kgsl-3d0/gpubusy"), "300 1000");
    let s = perf::sample(&proc_root, &sys_root, 5, Some("running frames=7 dmabuf=3"));
    assert_eq!(
        s,
        Sample {
            at_ms: 5,
            frames: Some(7),
            submitted: None,
            dmabuf: Some(3),
            cpu_ticks: Some(40),
            gpu_counters: Some((300, 1000)),
            gpu_percent: None
        }
    );
    let empty = perf::sample(&proc_root.join("none"), &sys_root.join("none"), 5, None);
    assert_eq!(
        empty,
        Sample {
            at_ms: 5,
            ..Sample::default()
        }
    );
}

#[test]
fn perf_reading_computes_rates_and_refuses_backwards_counters() {
    let prev = Sample {
        at_ms: 1_000,
        frames: Some(100),
        submitted: None,
        dmabuf: Some(40),
        cpu_ticks: Some(1_000),
        gpu_counters: None,
        gpu_percent: None,
    };
    let cur = Sample {
        at_ms: 2_000,
        frames: Some(160),
        submitted: None,
        dmabuf: Some(70),
        cpu_ticks: Some(1_200),
        gpu_counters: Some((250, 1_000)),
        gpu_percent: None,
    };
    let r = Reading::between(&prev, &cur, 8);
    assert_eq!(r.fps, Some(60.0));
    assert_eq!(r.dmabuf_ratio, Some(0.5));
    // 200 ticks = 2 s of CPU over 1 s on 8 CPUs.
    assert_eq!(r.cpu_percent, Some(25.0));
    assert_eq!(r.gpu_percent, Some(25.0));
    let with_percent = Sample {
        gpu_percent: Some(40),
        ..cur.clone()
    };
    assert_eq!(
        Reading::between(&prev, &with_percent, 8).gpu_percent,
        Some(40.0)
    );
    let restarted = Sample {
        at_ms: 3_000,
        frames: Some(3),
        submitted: None,
        dmabuf: Some(1),
        cpu_ticks: Some(10),
        gpu_counters: None,
        gpu_percent: None,
    };
    assert_eq!(Reading::between(&cur, &restarted, 8), Reading::default());
    assert_eq!(Reading::between(&cur, &cur, 8), Reading::default());
}

#[test]
fn gpu_reads_mediatek_ged_load_and_frequency_without_confusing_the_opp_index() {
    let sys = scratch();
    let ged = sys.join("kernel/ged/hal");
    write(&ged.join("gpu_utilization"), "71 2 27\n");
    write(&ged.join("current_freqency"), "3 850000\n");
    assert_eq!(perf::gpu_nodes(&sys), (Some(71), None));
    assert_eq!(perf::gpu_clock_mhz(&sys), Some(850));
    write(&ged.join("gpu_utilization"), "0 0 100\n");
    assert_eq!(perf::gpu_nodes(&sys), (Some(0), None));
    write(&ged.join("gpu_utilization"), "180 2 0\n");
    write(&ged.join("current_freqency"), "3 invalid\n");
    assert_eq!(perf::gpu_nodes(&sys), (None, None));
    assert_eq!(perf::gpu_clock_mhz(&sys), None);
}

#[test]
fn gpu_prefers_devfreq_and_falls_back_to_kbase_independently_per_metric() {
    let sys = scratch();
    let mali = sys.join("class/misc/mali0/device");
    write(&mali.join("utilization"), "52 %\n");
    write(&mali.join("clock"), "780\n");
    assert_eq!(perf::gpu_nodes(&sys), (Some(52), None));
    assert_eq!(perf::gpu_clock_mhz(&sys), Some(780));
    write(
        &sys.join("class/devfreq/13000000.mali/load"),
        "34@850000000\n",
    );
    assert_eq!(perf::gpu_nodes(&sys), (Some(34), None));
    assert_eq!(perf::gpu_clock_mhz(&sys), Some(780));
}

#[test]
fn perf_reads_mali_devfreq_thermals_meminfo_and_status_percentiles() {
    let proc_root = scratch();
    let sys_root = scratch();
    write(
        &proc_root.join("meminfo"),
        "MemTotal:       12288000 kB\nMemFree:         1000000 kB\nMemAvailable:    4096000 kB\n",
    );
    write(
        &sys_root.join("class/devfreq/13000000.mali/load"),
        "78@850000000\n",
    );
    write(
        &sys_root.join("class/devfreq/13000000.mali/cur_freq"),
        "850000000\n",
    );
    write(
        &sys_root.join("class/thermal/thermal_zone0/type"),
        "mtktscpu\n",
    );
    write(
        &sys_root.join("class/thermal/thermal_zone0/temp"),
        "64500\n",
    );
    write(
        &sys_root.join("class/thermal/thermal_zone1/type"),
        "mtktsgpu\n",
    );
    write(
        &sys_root.join("class/thermal/thermal_zone1/temp"),
        "68200\n",
    );
    write(&sys_root.join("class/power_supply/battery/temp"), "378\n");

    let status = "running frames=240 dmabuf=240 p95_ms=17.4 p99_ms=20.0 low1_fps=50.0 fps_cap=60";
    let s = perf::sample(&proc_root, &sys_root, 1000, Some(status));
    assert_eq!(s.gpu_percent, Some(78));

    let mut reading = Reading::default();
    reading.enrich_telemetry(&proc_root, &sys_root, Some(status));
    assert_eq!(reading.gpu_clock_mhz, Some(850));
    assert!((reading.soc_temp_c.unwrap() - 68.2).abs() < 0.05);
    assert!((reading.battery_temp_c.unwrap() - 37.8).abs() < 0.05);
    assert_eq!(reading.mem_used_mib, Some(8000));
    assert_eq!(reading.p95_ms, Some(17.4));
    assert_eq!(reading.p99_ms, Some(20.0));
    assert_eq!(reading.low1_fps, Some(50.0));
    assert_eq!(reading.fps_cap, Some(60));
    assert_eq!(reading.frame_gen_multiplier, None);

    let fg_status = "running frames=480 dmabuf=480 fps_cap=30 fg_mult=2 fg_active=1 fg_base=25.4 fg_out=50.8 fg_us=1820";
    reading.enrich_telemetry(&proc_root, &sys_root, Some(fg_status));
    assert_eq!(reading.frame_gen_multiplier, Some(2));
    assert!((reading.frame_gen_base_fps.unwrap() - 25.4).abs() < 0.05);
    assert!((reading.frame_gen_output_fps.unwrap() - 50.8).abs() < 0.05);
    assert_eq!(reading.frame_gen_synth_us, Some(1820));
}

#[test]
fn thermal_temps_ignores_hardware_trip_point_zones_like_sm8850_cpu_hw_trip() {
    let sys = scratch();
    let zones = [
        ("thermal_zone0", "cpullc-0-0\n", "39100\n"),
        ("thermal_zone36", "gpuss-0\n", "37200\n"),
        ("thermal_zone64", "cpu-hw-trip-0\n", "95000\n"),
        ("thermal_zone66", "cpu-hw-trip-1\n", "95000\n"),
        ("thermal_zone70", "gpuss-max-step\n", "90000\n"),
        ("thermal_zone80", "battery\n", "33000\n"),
    ];
    for (name, ty, temp) in zones {
        let dir = sys.join("class/thermal").join(name);
        write(&dir.join("type"), ty);
        write(&dir.join("temp"), temp);
    }
    let (soc, batt) = crate::perf::thermal_temps_c(&sys);
    assert_eq!(soc, Some(39.1));
    assert_eq!(batt, Some(33.0));
}

#[test]
fn kgsl_gpubusy_works_when_gpu_busy_percentage_is_absent() {
    let sys = scratch();
    let kgsl = sys.join("class/kgsl/kgsl-3d0");
    write(&kgsl.join("gpubusy"), "2000 10000\n");
    let (pct, counters) = crate::perf::gpu_nodes(&sys);
    assert_eq!(pct, None);
    assert_eq!(counters, Some((2000, 10000)));
}
