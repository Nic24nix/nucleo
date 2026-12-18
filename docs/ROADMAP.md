# Roadmap por Milestones (`nucleo`)

Cada milestone termina obrigatoriamente com:
1. Build sem warnings (`cargo build` + `cargo clippy -- -D warnings`).
2. Execução no QEMU com saída capturada pela porta série.
3. Execução dos testes unitários e de smoke test.
4. Commit Git com mensagem clara (`feat(mX): ...`).

---

## M1 — Boot + Serial "Hello kernel"
- Estrutura do workspace Cargo, `Makefile`, linker script `kernel/linker/x86_64.ld`.
- Contrato de boot Limine (`arch/x86_64/boot.rs`).
- Driver UART 16550 precoce (`arch/x86_64/serial.rs`).
- Logger `klog!` com níveis e buffer circular (`lib/log.rs`).
- GDT, TSS (com IST para `#DF`/`#NMI`/`#MC`) e IDT base (handlers de exceção com dump de registos).
- `panic_handler` que imprime pela porta série e entra em halt.
- **Critério de saída:** QEMU imprime `"Hello kernel"` pela porta série, dump do memory map e não faz triple fault (incluindo teste de `#BP` / `int3`).

## M2 — Memória (PMM, Paging, Heap)
- Parser/normalizador do memory map (`mm/memmap.rs`).
- Alocador físico **buddy** (`mm/pmm.rs`) com testes unitários no host.
- Paging de 4 níveis com `W^X` estrito (`NX` ligado), novo `PML4` mestre, `AddressSpace` (`arch/x86_64/paging.rs`, `mm/vmm.rs`).
- Reclaim da região `BootloaderReclaimable`.
- Heap do kernel: slab caches + fallback buddy (`mm/heap.rs`) ligado ao `#[global_allocator]`.
- Ativação de `SMEP`/`SMAP` se suportados.
- **Critério de saída:** alocar/libertar milhares de frames e objetos `Box`/`Vec` no QEMU; teste de escrita em `.rodata` dispara `#PF` limpo (sem corromper).

## M3 — Interrupções e Tempo
- Desativar PIC 8259 legado.
- Parser ACPI mínimo: RSDP → RSDT/XSDT → MADT + HPET (`arch/x86_64/acpi.rs`).
- Inicialização de LAPIC e IOAPIC (`arch/x86_64/apic.rs`).
- Relógio monotónico via HPET com fallback TSC (`arch/x86_64/hpet.rs`).
- Calibração do timer LAPIC (tick preemptivo de 10 ms).
- **Critério de saída:** QEMU mostra ticks periódicos com timestamps monotónicos crescentes em milissegundos e contagem exata de interrupções.

## M4 — Scheduler + Threads de Kernel
- Primitivas de sincronização: `SpinLock`, `IrqSpinLock`, `Mutex`, `Semaphore` (`lib/sync.rs`).
- `WaitQueue`, `Thread`, `Process`, `TaskContext` e troca de contexto em asm (`sched/`).
- Interface `SchedulerPolicy` + implementação Round-Robin com prioridades.
- Kernel stacks alocadas com guard page não mapeada abaixo.
- **Critério de saída:** 3+ kernel threads com prioridades distintas correm preemptivamente no QEMU, demonstrando `yield`, `sleep` e exclusão mútua com `Mutex`/`Semaphore`.

## M5 — Syscalls + Userspace Ring 3 + ELF Loader
- Configuração `SYSCALL`/`SYSRET` + stub asm (`arch/x86_64/syscall.rs`).
- Validação de ponteiros de utilizador e cópia segura (`mm/uaccess.rs`).
- Carregador ELF64 estático com validação `W^X` e construção de stack System V (`elf/`).
- Syscalls iniciais: `write`, `exit`, `exit_group`, `getpid`, `getppid`, `gettid`, `sched_yield`, `brk`, `mmap`, `munmap`, `mprotect`, `clock_gettime`, `nanosleep`, `fork`/`clone`, `execve`, `wait4`.
- Binário mínimo de teste em userspace: `tests/user-hello/`.
- **Critério de saída:** o kernel carrega `user-hello` em ring 3, o binário imprime mensagem via `write`, consulta `getpid`/`clock_gettime`, testa `mmap`/`fork`/`wait4` e termina com `exit(0)`. Teste negativo: ponteiro inválido em `write` retorna `-EFAULT` sem panic.

## M6 — VFS + initramfs + devfs + tmpfs
- Core VFS (`Inode`, `Dentry`, `FileOps`, `MountTable`, resolução de paths).
- Backend `initramfs` (`cpio` `newc`, só leitura) carregado como módulo Limine.
- Backend `tmpfs` (leitura/escrita em memória).
- Backend `devfs` (`/dev/null`, `/dev/zero`, `/dev/console`, `/dev/tty`, `/dev/ttyS0`).
- Syscalls: `open`, `close`, `read`, `write` (via VFS), `lseek`, `stat`, `fstat`, `dup`, `dup2`, `getcwd`, `chdir`, `mkdir`, `rmdir`, `unlink`, `getdents64`, `ioctl`.
- **Critério de saída:** `user-hello` é carregado **a partir do initramfs** via VFS, lê ficheiro, cria/escreve/lê em `/tmp`, escreve em `/dev/console` e lista diretórios.

## M7 — Framework de Drivers (PCI, virtio-blk, teclado, framebuffer)
- `Device`, `Bus`, `Driver`, `DriverRegistry` (`drivers/registry.rs`).
- Consola linear framebuffer com fonte bitmap 8×16 + ANSI básico (`/dev/fb0`).
- Driver teclado PS/2 (IRQ1, scancode set 1, `/dev/kbd`).
- Enumeração PCI (config space, BARs, classes, IRQs).
- Driver `virtio-blk` (virtqueue DMA, leitura/escrita de setores, `/dev/vda`).
- **Critério de saída:** QEMU lista dispositivos PCI, lê/escreve setores num disco virtio-blk de teste e verifica integridade, inicializa teclado PS/2 e consola framebuffer.

## M8 — IPC, Sinais e SMP
- Pipes (`pipe`), `SIGPIPE`/EOF, bloqueio via `WaitQueue`.
- Sinais (`rt_sigaction`, `rt_sigprocmask`, `rt_sigreturn`, `kill`, `SIGCHLD`).
- Memória partilhada (`shmget`, `shmat`, `shmdt`).
- RCU simples (`lib/rcu.rs`) com contadores per-CPU de época.
- Arranque SMP de APs (mínimo `-smp 4` no QEMU), filas per-CPU, work-stealing, IPI reschedule e TLB shootdown.
- **Critério de saída:** QEMU com `-smp 4` mostra todos os CPUs online, testa pipes entre pai/filho, entrega/handler de sinal, shm partilhada e escalonamento concorrente em múltiplos cores.

## Extensão opcional (pós-M8)
- Driver `ext2` em modo leitura.
- Copy-on-Write em `fork()`.
- Esqueleto `arch/aarch64/` para validar a portabilidade da camada de abstração.
