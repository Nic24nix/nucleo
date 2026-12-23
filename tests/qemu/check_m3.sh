#!/usr/bin/env bash
set -euo pipefail

# Relative tolerance factor for tick/clock coherence: accepts ratios in
# [1/TOL, TOL] (with TOL=4: between 0.25x and 4x of the expected value).
TOL=4

ISO_PATH="${1:-build/nucleo.iso}"
LOG_FILE="build/m3_serial.log"
TIMEOUT_SECS=60
PASS_MARKER="PASS: M3 smoke test succeeded."

mkdir -p build
rm -f "$LOG_FILE"

# Same serial capture mechanism as check_m2.sh.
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
    if [ -f "$LOG_FILE" ] && grep -Fq "$PASS_MARKER" "$LOG_FILE"; then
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

echo "=== M3 QEMU Serial Output ==="
cat "$LOG_FILE" || true
echo "============================="

if ! grep -Fq "$PASS_MARKER" "$LOG_FILE"; then
    echo "FAIL: M3 failsafe timeout (${TIMEOUT_SECS}s) or QEMU exited before PASS"
    exit 1
fi

if grep -Fq "FAIL: M3 tick timeout" "$LOG_FILE"; then
    echo "FAIL: M3 tick timeout reported by kernel"
    exit 1
fi

for needle in \
    "Hello kernel!" \
    "M3: pic masked=yes" \
    "M3: lapic base matches madt" \
    "M3: hpet period_fs=" \
    "M3: tsc hz=" \
    "M3: clock source=" \
    "M3: monotonic ns1=" \
    "M3: self-ipi eoi=ok" \
    "M3: ioapic entries=" \
    "M3: map free_before_map=" \
    "M3: tick count=" \
    "M3: ioapic masked==entries spurious=" \
    "M3: free relation ok (free_after_map == free_before_map - tables)" \
    "$PASS_MARKER"; do
    if ! grep -Fq "$needle" "$LOG_FILE"; then
        echo "FAIL: missing expected output line: $needle"
        exit 1
    fi
done

tick_line=$(grep -F "M3: tick count=" "$LOG_FILE" | tail -n 1)
tsc_line=$(grep -F "M3: tsc hz=" "$LOG_FILE" | tail -n 1)
mono_line=$(grep -F "M3: monotonic ns1=" "$LOG_FILE" | tail -n 1)
ioapic_line=$(grep -F "M3: ioapic entries=" "$LOG_FILE" | tail -n 1)
final_spur_line=$(grep -F "M3: ioapic masked==entries spurious=" "$LOG_FILE" | tail -n 1)
map_line=$(grep -F "M3: map free_before_map=" "$LOG_FILE" | tail -n 1)

count=$(printf '%s\n' "$tick_line" | sed -n 's/.*tick count=\([0-9][0-9]*\).*/\1/p')
tsc_delta=$(printf '%s\n' "$tick_line" | sed -n 's/.*tsc_delta=\([0-9][0-9]*\).*/\1/p')
hpet_ns_delta=$(printf '%s\n' "$tick_line" | sed -n 's/.*hpet_ns_delta=\([0-9][0-9]*\).*/\1/p')
tsc_hz=$(printf '%s\n' "$tsc_line" | sed -n 's/.*tsc hz=\([0-9][0-9]*\).*/\1/p')
ns1=$(printf '%s\n' "$mono_line" | sed -n 's/.*ns1=\([0-9][0-9]*\).*/\1/p')
ns2=$(printf '%s\n' "$mono_line" | sed -n 's/.*ns2=\([0-9][0-9]*\).*/\1/p')
io_entries=$(printf '%s\n' "$ioapic_line" | sed -n 's/.*entries=\([0-9][0-9]*\).*/\1/p')
io_masked=$(printf '%s\n' "$ioapic_line" | sed -n 's/.*masked=\([0-9][0-9]*\).*/\1/p')
io_spurious=$(printf '%s\n' "$ioapic_line" | sed -n 's/.*spurious=\([0-9][0-9]*\).*/\1/p')
final_spurious=$(printf '%s\n' "$final_spur_line" | sed -n 's/.*spurious=\([0-9][0-9]*\).*/\1/p')
free_before_map=$(printf '%s\n' "$map_line" | sed -n 's/.*free_before_map=\([0-9][0-9]*\).*/\1/p')
free_after_map=$(printf '%s\n' "$map_line" | sed -n 's/.*free_after_map=\([0-9][0-9]*\).*/\1/p')
tables=$(printf '%s\n' "$map_line" | sed -n 's/.*tables=\([0-9][0-9]*\).*/\1/p')

for field in count tsc_delta hpet_ns_delta tsc_hz ns1 ns2 \
             io_entries io_masked io_spurious final_spurious \
             free_before_map free_after_map tables; do
    if [ -z "${!field}" ]; then
        echo "FAIL: could not parse M3 field: $field"
        exit 1
    fi
done

# Tolerance helper: accepts value in [expected/TOL, expected*TOL] using
# integer arithmetic (avoids floats in POSIX shell).
within_tol() {
    local value=$1 expected=$2
    [ "$expected" -gt 0 ] || return 1
    local low=$(( expected / TOL ))
    [ "$low" -lt 1 ] && low=1
    [ "$value" -ge "$low" ] && [ "$value" -le $(( expected * TOL )) ]
}

# 1. Tick count advances (positive, no hardcoded expected count).
if [ "$count" -le 0 ] || [ "$hpet_ns_delta" -le 0 ] || [ "$tsc_delta" -le 0 ]; then
    echo "FAIL: tick count or deltas did not advance (count=$count tsc_delta=$tsc_delta hpet_ns_delta=$hpet_ns_delta)"
    exit 1
fi

# 2. hpet_ns_delta vs count * 10 ms within TOL.
expected_hpet_ns=$(( count * 10000000 ))
if ! within_tol "$hpet_ns_delta" "$expected_hpet_ns"; then
    echo "FAIL: hpet_ns_delta=$hpet_ns_delta outside [$(($expected_hpet_ns / TOL)), $(($expected_hpet_ns * TOL))] for count=$count"
    exit 1
fi

# 3. TSC/HPET coherence: tsc_delta spans first..last tick, i.e. (count-1)
# intervals of 10 ms; compare tsc_delta / tsc_hz against that window within TOL.
tsc_as_ns=$(( (tsc_delta * 1000000000) / tsc_hz ))
expected_tsc_ns=$(( (count - 1) * 10000000 ))
if ! within_tol "$tsc_as_ns" "$expected_tsc_ns"; then
    echo "FAIL: tsc_as_ns=$tsc_as_ns outside TOL=$TOL of expected_tsc_ns=$expected_tsc_ns (count-1 ticks)"
    exit 1
fi

# 4. IOAPIC all entries masked and no spurious interrupts.
if [ "$io_masked" != "$io_entries" ] || [ "$io_spurious" != 0 ] || [ "$final_spurious" != 0 ]; then
    echo "FAIL: ioapic entries=$io_entries masked=$io_masked spurious=$io_spurious final_spurious=$final_spurious"
    exit 1
fi

# 5. Page-table frame accounting relation.
if [ "$free_after_map" -ne $(( free_before_map - tables )) ]; then
    echo "FAIL: free_after_map=$free_after_map != free_before_map - tables ($free_before_map - $tables)"
    exit 1
fi

# 6. Monotonic clock advances.
if [ "$ns2" -le "$ns1" ]; then
    echo "FAIL: monotonic ns2=$ns2 did not advance past ns1=$ns1"
    exit 1
fi

echo "M3 relations: count=$count hpet_ns_delta=$hpet_ns_delta tsc_as_ns=$tsc_as_ns expected_tsc_ns=$expected_tsc_ns TOL=$TOL ioapic=$io_masked/$io_entries spurious=$final_spurious page_tables=$tables"
echo "PASS: M3 smoke test succeeded."
