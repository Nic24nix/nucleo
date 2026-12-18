#!/usr/bin/env bash
set -euo pipefail

ISO_PATH="${1:-build/nucleo.iso}"
LOG_FILE="build/m1_serial.log"
TIMEOUT_SECS=15

mkdir -p build
rm -f "$LOG_FILE"

set +e
timeout "${TIMEOUT_SECS}s" qemu-system-x86_64 \
    -machine q35 \
    -cpu qemu64,+smep,+smap \
    -m 256M \
    -no-reboot \
    -no-shutdown \
    -display none \
    -serial "file:${LOG_FILE}" \
    -cdrom "$ISO_PATH"
STATUS=$?
set -e

# timeout exits 124 when QEMU halted peacefully waiting for shutdown.
if [[ "$STATUS" -ne 0 && "$STATUS" -ne 124 ]]; then
    echo "FAIL: QEMU exited unexpectedly with status $STATUS"
    cat "$LOG_FILE" || true
    exit 1
fi

echo "=== M1 QEMU Serial Output ==="
cat "$LOG_FILE"
echo "============================="

for needle in \
    "Hello kernel!" \
    "HHDM offset =" \
    "Memory map (" \
    "GDT, TSS (IST1-3), and IDT initialized." \
    "M1 self-test passed: returned cleanly from #BP handler." \
    "M1 complete."
do
    if ! grep -Fq "$needle" "$LOG_FILE"; then
        echo "FAIL: missing expected output line: $needle"
        exit 1
    fi
done

echo "PASS: M1 smoke test succeeded."
