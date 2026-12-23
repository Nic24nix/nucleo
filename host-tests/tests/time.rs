use nucleo_mm::time::{
    hpet_ticks_to_ns, ns_to_hpet_ticks, ns_to_ticks, ticks_to_ns, AccumulatingCounter,
};

#[test]
fn hpet_tick_ns_roundtrip_reasonable() {
    // 10 ns period (10000000 fs) => 100 MHz
    let period_fs = 10_000_000u64;
    assert_eq!(hpet_ticks_to_ns(100, period_fs), 1000);
    assert_eq!(ns_to_hpet_ticks(1000, period_fs), 100);
}

#[test]
fn tsc_tick_ns_roundtrip_reasonable() {
    let hz = 2_000_000_000u64; // 2 GHz
    assert_eq!(ticks_to_ns(2_000_000, hz), 1_000_000);
    assert_eq!(ns_to_ticks(1_000_000, hz), 2_000_000);
}

#[test]
fn conversions_use_u128_no_overflow() {
    let period_fs = 100_000_000u64; // 100ns max allowed by our check
    let ticks = u64::MAX / 2;
    let ns = hpet_ticks_to_ns(ticks, period_fs);
    // Just ensure it doesn't panic and is monotonic for smaller values.
    assert!(ns > hpet_ticks_to_ns(1_000_000, period_fs));

    let hz = 3_000_000_000u64;
    let t = u64::MAX / 2;
    let n = ticks_to_ns(t, hz);
    assert!(n > 0);
}

#[test]
fn accumulating_counter_handles_32bit_wrap() {
    let mut c = AccumulatingCounter::new(32, u32::MAX as u64 - 5);
    assert_eq!(c.update(u32::MAX as u64 - 5), 0);
    assert_eq!(c.update(10), 16); // wrapped across 2^32
    assert_eq!(c.update(20), 26);
}

#[test]
fn accumulating_counter_handles_64bit_wrap() {
    let mut c = AccumulatingCounter::new(64, u64::MAX - 2);
    assert_eq!(c.update(u64::MAX - 2), 0);
    assert_eq!(c.update(3), 6); // wrap
    assert_eq!(c.value(), 6);
}
