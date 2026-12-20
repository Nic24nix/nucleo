#!/usr/bin/env bash
set -euo pipefail

ISO_PATH="${1:-build/nucleo.iso}"
LOG_FILE="build/m2_serial.log"
TIMEOUT_SECS=20

mkdir -p build
rm -f "$LOG_FILE"

# Run QEMU in background; terminate it as soon as PASS markers are observed.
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
    "PMM: selftest ok" \
    "PMM: relations ok (managed==expected, free==managed, free_after==free_before)"; do
    if ! grep -Fq "$needle" "$LOG_FILE"; then
        echo "FAIL: missing expected output line: $needle"
        exit 1
    fi
done

# Relation validation (no literal expected numeric values):
# Parse the PMM line and confirm managed==expected, free==managed, and
# selftest reports free_before==free_after.
pmm_line=$(grep -F "PMM: managed_base=" "$LOG_FILE" | tail -n 1)
self_line=$(grep -F "PMM: selftest ok" "$LOG_FILE" | tail -n 1)

managed=$(printf '%s\n' "$pmm_line" | sed -n 's/.*managed_frames=\([0-9][0-9]*\).*/\1/p')
free=$(printf '%s\n' "$pmm_line" | sed -n 's/.*free_frames=\([0-9][0-9]*\).*/\1/p')
expected=$(printf '%s\n' "$pmm_line" | sed -n 's/.*expected_managed=\([0-9][0-9]*\).*/\1/p')
free_before=$(printf '%s\n' "$self_line" | sed -n 's/.*free_before=\([0-9][0-9]*\).*/\1/p')
free_after=$(printf '%s\n' "$self_line" | sed -n 's/.*free_after=\([0-9][0-9]*\).*/\1/p')

if [ -z "$managed" ] || [ -z "$free" ] || [ -z "$expected" ] || [ -z "$free_before" ] || [ -z "$free_after" ]; then
    echo "FAIL: could not parse PMM relation fields"
    echo "PMM line: $pmm_line"
    echo "Selftest line: $self_line"
    exit 1
fi

if [ "$managed" != "$expected" ]; then
    echo "FAIL: managed_frames ($managed) != expected_managed ($expected)"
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

echo "PASS: M2 smoke test succeeded."
