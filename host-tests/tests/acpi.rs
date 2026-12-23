use nucleo_mm::acpi::{
    parse_hpet, parse_madt, parse_rsdp, parse_rsdt_entries, parse_xsdt_entries, validate_sdt,
    AcpiError,
};

fn set_checksum(bytes: &mut [u8]) {
    bytes[9] = 0;
    let sum = bytes.iter().fold(0u8, |acc, b| acc.wrapping_add(*b));
    bytes[9] = 0u8.wrapping_sub(sum);
}

fn make_rsdp_v1(rsdt: u32) -> [u8; 20] {
    let mut b = [0u8; 20];
    b[0..8].copy_from_slice(b"RSD PTR ");
    b[15] = 0;
    b[16..20].copy_from_slice(&rsdt.to_le_bytes());
    set_checksum(&mut b);
    b
}

fn make_rsdp_v2(rsdt: u32, xsdt: u64) -> [u8; 36] {
    let mut b = [0u8; 36];
    b[0..8].copy_from_slice(b"RSD PTR ");
    b[15] = 2;
    b[16..20].copy_from_slice(&rsdt.to_le_bytes());
    b[20..24].copy_from_slice(&(36u32).to_le_bytes());
    b[24..32].copy_from_slice(&xsdt.to_le_bytes());
    b[9] = 0;
    let sum1 = b[..20].iter().fold(0u8, |acc, x| acc.wrapping_add(*x));
    b[9] = 0u8.wrapping_sub(sum1);
    b[32] = 0;
    let sum2 = b.iter().fold(0u8, |acc, x| acc.wrapping_add(*x));
    b[32] = 0u8.wrapping_sub(sum2);
    b
}

fn make_sdt(sig: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut b = vec![0u8; 36 + payload.len()];
    b[0..4].copy_from_slice(sig);
    let len = b.len() as u32;
    b[4..8].copy_from_slice(&len.to_le_bytes());
    b[36..].copy_from_slice(payload);
    set_checksum(&mut b);
    b
}

#[test]
fn rsdp_v1_valid() {
    let rsdp = parse_rsdp(&make_rsdp_v1(0x1234_5000)).unwrap();
    assert_eq!(rsdp.rsdt_address, 0x1234_5000);
    assert_eq!(rsdp.xsdt_address, None);
    assert_eq!(rsdp.mode_name(), "RSDT");
}

#[test]
fn rsdp_v2_prefers_xsdt() {
    let rsdp = parse_rsdp(&make_rsdp_v2(0x1111_0000, 0x0000_0000_2222_0000)).unwrap();
    assert_eq!(rsdp.root_table_address(), 0x0000_0000_2222_0000);
    assert_eq!(rsdp.mode_name(), "XSDT");
}

#[test]
fn rsdp_bad_checksum_rejected() {
    let mut b = make_rsdp_v1(0x1000);
    b[10] ^= 1;
    assert_eq!(parse_rsdp(&b), Err(AcpiError::BadChecksum));
}

#[test]
fn sdt_bad_checksum_rejected() {
    let mut b = make_sdt(b"TEST", &[]);
    b[10] ^= 1;
    assert_eq!(validate_sdt(&b, b"TEST"), Err(AcpiError::BadChecksum));
}

#[test]
fn rsdp_too_small() {
    assert_eq!(parse_rsdp(&[0u8; 8]), Err(AcpiError::TooSmall));
}

#[test]
fn rsdt_and_xsdt_entries() {
    let mut rsdt_payload = Vec::new();
    for addr in [0x1000u32, 0x2000u32, 0x3000u32] {
        rsdt_payload.extend_from_slice(&addr.to_le_bytes());
    }
    let rsdt = make_sdt(b"RSDT", &rsdt_payload);
    let addrs: Vec<u64> = parse_rsdt_entries(&rsdt).unwrap().collect();
    assert_eq!(addrs, vec![0x1000, 0x2000, 0x3000]);

    let mut xsdt_payload = Vec::new();
    for addr in [0x1000u64, 0x8000_0000_0000_2000u64] {
        xsdt_payload.extend_from_slice(&addr.to_le_bytes());
    }
    let xsdt = make_sdt(b"XSDT", &xsdt_payload);
    let addrs: Vec<u64> = parse_xsdt_entries(&xsdt).unwrap().collect();
    assert_eq!(addrs, vec![0x1000, 0x8000_0000_0000_2000]);
}

#[test]
fn rsdt_bad_entry_length_rejected() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&0x1000u32.to_le_bytes());
    payload.push(0);
    let rsdt = make_sdt(b"RSDT", &payload);
    assert_eq!(
        parse_rsdt_entries(&rsdt).err(),
        Some(AcpiError::InvalidLength)
    );
}

#[test]
fn madt_parses_entries_and_ignores_unknown() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&0xfee0_00f0u32.to_le_bytes());
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.extend_from_slice(&[0, 8, 1, 2]);
    payload.extend_from_slice(&1u32.to_le_bytes());
    payload.extend_from_slice(&[1, 12, 7, 0]);
    payload.extend_from_slice(&0xfec0_0000u32.to_le_bytes());
    payload.extend_from_slice(&24u32.to_le_bytes());
    payload.extend_from_slice(&[2, 10, 0, 0]);
    payload.extend_from_slice(&2u32.to_le_bytes());
    payload.extend_from_slice(&0u16.to_le_bytes());
    payload.extend_from_slice(&[99, 8, 1, 2, 3, 4, 5, 6]);
    payload.extend_from_slice(&[4, 6, 0xff, 0x05, 0x00, 1]);
    payload.extend_from_slice(&[5, 12, 0, 0]);
    payload.extend_from_slice(&0xfee0_1000u64.to_le_bytes());

    let madt_bytes = make_sdt(b"APIC", &payload);
    let madt = parse_madt(&madt_bytes).unwrap();
    assert_eq!(madt.local_apic_address, 0xfee0_1000);
    assert!(madt.dual_8259_legacy);
    assert_eq!(madt.local_apic_count, 1);
    assert_eq!(madt.local_apics[0].unwrap().apic_id, 2);
    assert_eq!(madt.io_apic_count, 1);
    assert_eq!(madt.io_apics[0].unwrap().address, 0xfec0_0000);
    assert_eq!(madt.override_count, 1);
    assert_eq!(madt.overrides[0].unwrap().gsi, 2);
    assert_eq!(madt.lapic_nmi_count, 1);
    assert!(madt.has_address_override);
}

#[test]
fn madt_rejects_invalid_entry_length() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&0xfee0_00f0u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend_from_slice(&[0, 1]);
    let madt = make_sdt(b"APIC", &payload);
    assert_eq!(parse_madt(&madt).err(), Some(AcpiError::InvalidEntryLength));
}

#[test]
fn madt_rejects_zero_length_entry() {
    let mut payload = Vec::new();
    payload.extend_from_slice(&0xfee0_00f0u32.to_le_bytes());
    payload.extend_from_slice(&0u32.to_le_bytes());
    payload.extend_from_slice(&[1, 0]);
    let madt = make_sdt(b"APIC", &payload);
    assert_eq!(parse_madt(&madt).err(), Some(AcpiError::InvalidEntryLength));
}

#[test]
fn hpet_parses_valid_table() {
    let mut b = vec![0u8; 56];
    b[0..4].copy_from_slice(b"HPET");
    b[4..8].copy_from_slice(&56u32.to_le_bytes());
    let block_id: u32 = 1 | (2 << 8) | (1 << 13) | (1 << 15) | (0x8086 << 16);
    b[36..40].copy_from_slice(&block_id.to_le_bytes());
    b[40] = 0;
    b[41] = 64;
    b[42] = 0;
    b[43] = 0;
    b[44..52].copy_from_slice(&0xfed0_0000u64.to_le_bytes());
    b[52] = 7;
    b[53..55].copy_from_slice(&14318u16.to_le_bytes());
    b[55] = 1;
    set_checksum(&mut b);
    let hpet = parse_hpet(&b).unwrap();
    assert_eq!(hpet.hardware_rev, 1);
    assert_eq!(hpet.comparator_count, 2);
    assert!(hpet.counter_size_64);
    assert!(hpet.legacy_replacement);
    assert_eq!(hpet.pci_vendor_id, 0x8086);
    assert_eq!(hpet.base_address.address, 0xfed0_0000);
    assert_eq!(hpet.hpet_number, 7);
    assert_eq!(hpet.minimum_tick_fs, 14318);
    assert_eq!(hpet.page_protection, 1);
}

#[test]
fn hpet_accepts_zero_minimum_tick() {
    let mut b = vec![0u8; 56];
    b[0..4].copy_from_slice(b"HPET");
    b[4..8].copy_from_slice(&56u32.to_le_bytes());
    b[36..40].copy_from_slice(&1u32.to_le_bytes());
    b[40] = 0;
    b[44..52].copy_from_slice(&0xfed0_0000u64.to_le_bytes());
    b[52] = 3;
    b[53..55].copy_from_slice(&0u16.to_le_bytes()); // table min tick may be 0
    set_checksum(&mut b);
    let hpet = parse_hpet(&b).unwrap();
    assert_eq!(hpet.minimum_tick_fs, 0);
    assert_eq!(hpet.base_address.address, 0xfed0_0000);
}

#[test]
fn hpet_rejects_bad_space() {
    let mut b = vec![0u8; 56];
    b[0..4].copy_from_slice(b"HPET");
    b[4..8].copy_from_slice(&56u32.to_le_bytes());
    b[36..40].copy_from_slice(&1u32.to_le_bytes());
    b[40] = 1; // non-system-memory space
    b[44..52].copy_from_slice(&0xfed0_0000u64.to_le_bytes());
    b[53..55].copy_from_slice(&100u16.to_le_bytes());
    set_checksum(&mut b);
    assert_eq!(parse_hpet(&b), Err(AcpiError::UnsupportedAddressSpace));
}
