#!/usr/bin/env bash
set -euo pipefail

ISO_PATH="${1:-build/nucleo.iso}"
LOG_FILE="build/m2_serial.log"
TIMEOUT_SECS=20

mkdir -p build
rm -f "$LOG_FILE"

# Run QEMU in background; terminate as soon as the PASS markers are observed.
qemu-system-x86_64 \
    -machine q35 \
    -cpu qemu64,+smep,+smap \
    -m 256M \
    -no-reboot \
    -no-shutdown \
    -display none \
    -serial "file:${LOG_FILE}" \
    -cdrom "$ISO_PATH" >/dev/null 2>&1 &
QEMU_PID=$!

cleanup() {
    if kill -0 "$QEMU_PID" >/dev/null 2>&1; then
        kill "$QEMU_PID" >/dev/null 2>&1 || true
        wait "$QEMU_PID" >/dev/null 2>&1 || true
    fi
}
trap cleanup EXIT

deadline=$(( $(date +%s) + TIMEOUT_SECS ))
while [ "$(date +%s)" -lt "$deadline" ]; do
    if [ -f "$LOG_FILE" ] && grep -Fq "PMM: relations ok (managed==expected, free==managed, free_after==free_before)" "$LOG_FILE"; then
        # Give serial output a moment to flush, then stop QEMU immediately.
        sleep 0.1
        cleanup
        break
    fi
    if ! kill -0 "$QEMU_PID" >/dev/null 2>&1; then
        break
    fi
    sleep 0.1
done

echo "=== M2 QEMU Serial Output ==="
cat "$LOG_FILE" || true
echo "============================="

for needle in \
    "Hello kernel!" \
    "HHDM offset =" \
    "Memory map (" \
    "GDT, TSS (IST1-3), and IDT initialized." \
    "M1 self-test passed: returned cleanly from #BP handler." \
    "M1 complete." \
    "PMM: metadata" \
    "PMM: final usable region" \
    "PMM: selftest ok" \
    "PMM: relations ok (managed==expected, free==managed, free_after==free_before)"; do
    if ! grep -Fq "$needle" "$LOG_FILE"; then
        echo "FAIL: missing expected output line: $needle"
        exit 1
    fi
done

# Relation validation with no literal expected numeric values.
# managed/free come from the buddy allocator counters (logged by the kernel).
# expected is recomputed here by summing frames from the final normalized
# Usable regions printed by the kernel; this is independent of
# BuddyAllocator::total_managed_frames().
pmm_line=$(grep -F "PMM: managed_base=" "$LOG_FILE" | tail -n 1)
self_line=$(grep -F "PMM: selftest ok" "$LOG_FILE" | tail -n 1)

managed=$(printf '%s\n' "$pmm_line" | sed -n 's/.*managed_frames=\([0-9][0-9]*\).*/\1/p')
free=$(printf '%s\n' "$pmm_line" | sed -n 's/.*free_frames=\([0-9][0-9]*\).*/\1/p')
expected_reported=$(printf '%s\n' "$pmm_line" | sed -n 's/.*expected_managed=\([0-9][0-9]*\).*/\1/p')
first_mib=$(printf '%s\n' "$pmm_line" | sed -n 's/.*first_mib=\([0-9][0-9]*\).*/\1/p')
page_size=$(printf '%s\n' "$pmm_line" | sed -n 's/.*page_size=\([0-9][0-9]*\).*/\1/p')
managed_base_hex=$(printf '%s\n' "$pmm_line" | sed -n 's/.*managed_base=\(0x[0-9a-fA-F]*\).*/\1/p')
span_frames=$(printf '%s\n' "$pmm_line" | sed -n 's/.*span_frames=\([0-9][0-9]*\).*/\1/p')

if [ -z "$managed" ] || [ -z "$free" ] || [ -z "$expected_reported" ] || \
   [ -z "$first_mib" ] || [ -z "$page_size" ] || [ -z "$managed_base_hex" ] || \
   [ -z "$span_frames" ]; then
    echo "FAIL: could not parse PMM relation fields"
    echo "PMM line: $pmm_line"
    echo "Selftest line: $self_line"
    exit 1
fi

managed_base=$((16#${managed_base_hex#0x}))
span_end=$((managed_base + span_frames * page_size))

# Independent sum over the final normalized Usable regions:
# start = max(region.base, FIRST_MIB, managed_base)
# end   = min(region.base + region.len, span_end)
# then round inward to PAGE_SIZE and add (end - start) / PAGE_SIZE frames.
expected_from_map=$(awk \
    -v first_mib="$first_mib" \
    -v page_size="$page_size" \
    -v managed_base="$managed_base" \
    -v span_end="$span_end" '
    /PMM: final usable region base=/ {
        base = $0; sub(/^.*final usable region base=/, "", base); sub(/ .*$/, "", base)
        len = $0; sub(/^.* len=/, "", len); sub(/ .*$/, "", len)
        start = base + 0
        end = start + len + 0
        if (start < first_mib) start = first_mib
        if (start < managed_base) start = managed_base
        if (end > span_end) end = span_end
        rem = start % page_size
        if (rem != 0) start += page_size - rem
        end -= end % page_size
        if (end > start) total += int((end - start) / page_size)
    }
    END { printf "%d", total + 0 }
' "$LOG_FILE")

free_before=$(printf '%s\n' "$self_line" | sed -n 's/.*free_before=\([0-9][0-9]*\).*/\1/p')
free_after=$(printf '%s\n' "$self_line" | sed -n 's/.*free_after=\([0-9][0-9]*\).*/\1/p')

if [ -z "$free_before" ] || [ -z "$free_after" ]; then
    echo "FAIL: could not parse selftest free_before/free_after"
    echo "Selftest line: $self_line"
    exit 1
fi

if [ "$expected_from_map" != "$expected_reported" ]; then
    echo "FAIL: expected_from_map ($expected_from_map) != kernel expected_managed ($expected_reported)"
    exit 1
fi
if [ "$managed" != "$expected_from_map" ]; then
    echo "FAIL: managed_frames ($managed) != expected_from_map ($expected_from_map)"
    exit 1
fi
if [ "$free" != "$managed" ]; then
    echo "FAIL: free_frames ($free) != managed_frames ($managed)"
    exit 1
fi
if [ "$free_after" != "$free_before" ]; then
    echo "FAIL: free_after ($free_after) != free_before ($free_before)"
    exit 1
fi

echo "M2 relations: managed=$managed expected_from_map=$expected_from_map free=$free free_before=$free_before free_after=$free_after"
echo "PASS: M2 smoke test succeeded."
