# Roadmap por Milestones (`nucleo`)

Cada milestone termina obrigatoriamente com:
1. Build sem warnings (`cargo build` + `cargo clippy -- -D warnings`).
2. Execução no QEMU com saída capturada pela porta série.
3. Execução dos testes unitários e smoke test.
4. Commit Git com mensagem clara (`feat(mX): ...`).

---

## M1 — Boot + Serial "Hello kernel"
- Workspace Cargo, `Makefile`, linker script `kernel/linker/x86_64.ld`.
- Contrato de boot Limine Base Rev. 3 (`arch/x86_64/boot.rs`) com `PAGING_MODE` (4-level), `STACK_SIZE`, `HHDM`, `MEMMAP`, `EXECUTABLE_ADDRESS`, `EXECUTABLE_CMDLINE`, `FRAMEBUFFER`, `MODULE`, `RSDP`.
- `_start` carrega stack própria alinhada a 16 bytes (compensando o endereço de retorno `0` empurrado pelo Limine).
- Driver UART 16550 precoce (`arch/x86_64/serial.rs`).
- Logger `klog!` com níveis e buffer circular (`lib/log.rs`).
- GDT, TSS (com IST para `#DF`/`#NMI`/`#MC`) e IDT base (handlers de exceção com dump de registos).
- `panic_handler` que imprime pela porta série e entra em halt.
- **Critério de saída:** QEMU imprime `"Hello kernel"` pela porta série, dump do memory map e offset dinâmico da HHDM, e não faz triple fault (incluindo teste de `#BP` / `int3`).

## M2 — Memória (PMM Buddy) — CONCLUÍDO
- Parser/cópia do memory map (`mm/memmap.rs`) com normalização: regiões `Usable` arredondadas
  para dentro, outras para fora, e exclusão do primeiro MiB.
- Alocador físico **buddy** (`mm/buddy.rs`, ordens 0..=11) com testes de propriedade no host.
- Integração no boot: PML4 herdada do bootloader, buddy inicializado com carve-out de metadados
  marcado `Reserved` no mapa final; a base do buddy é alinhada para baixo a `MAX_BLOCK_SIZE`.
- Validação no QEMU: `check_m2.sh` verifica relações (managed/expected/free, antes/depois do
  selftest) e termina imediatamente ao ver PASS; `alloc(4)` é validado como 64 KiB-aligned.
- **Critério de saída atingido:** `cargo test -p nucleo-host-tests`, `make clippy`, `make fmt` e
  `make run-headless` passam; o selftest PMM imprime `PMM: relations ok` e `PASS: M2 smoke test succeeded.`
- **Limitações conhecidas:** `alloc` faz scan linear; `free` é linear no tamanho do bloco;
  o PMM ainda não faz reclaim de `BootloaderReclaimable`.
- **Fora deste fecho do M2 (fase posterior):** paging W^X/NX com PML4 própria, PAT/WC,
  heap/`#[global_allocator]`, SMEP/SMAP, mapeamento explícito de ACPI/RSDP e o teste de `#PF` em `.rodata`.

## M3 — Interrupções, Tempo e `PerCpu` inicial — CONCLUÍDO
- Paging W^X/NX, PML4 própria do kernel, HHDM em runtime, PAT com WC e janela MMIO UC (`arch/x86_64/paging.rs`).
- Estrutura **`PerCpu`** (1 CPU, BSP) instalada via `IA32_GS_BASE`, com `cpu_id`, `apic_id`, `current_thread`, `preempt_count` e `tss` (`arch/x86_64/percpu.rs`).
- PIC 8259 legado mascarado (`0x21`/`0xA1 = 0xFF` com readback).
- Parser ACPI mínimo: RSDP (mapeado explicitamente) → RSDT/XSDT → MADT + HPET (`arch/x86_64/acpi.rs`).
- Mapeamento MMIO explícito e inicialização de LAPIC e IOAPIC (`lapic.rs`, `ioapic.rs`); IDT para vetores `32..=255` com EOI e prova de self-IPI (vetor `0x40`) com verificação de limpeza do bit ISR (`idt.rs`).
- Relógio monotónico via HPET (validação de `period_fs`, contador 32/64 bits com acumulador) e calibração/fallback TSC via PIT canal 2 em polling (`hpet.rs`, `time.rs`, `mm/time.rs`).
- Timer LAPIC periódico calibrado contra o relógio monotónico: divisor `/16`, tick de 10 ms, vetor `0x30`; handler mínimo (contador atómico + `rdtsc` + EOI), **sem scheduler nem preempção**.
- **Critério de saída atingido:** `check_m3.sh` (failsafe 60 s, `TOL=4`) verifica avanço de ticks, coerência HPET/TSC na janela `(count-1)*10 ms`, IOAPIC totalmente mascarado sem espúrios, relação de frames de tabelas de página e monotonicidade; `make run-headless` passa `check_m1.sh`, `check_m2.sh` e `check_m3.sh`.
- **Limitações conhecidas:** ver `AGENTS.md` (alias HHDM RW do kernel, frames de tabelas leaked, ramos NXE/WP não exercitados, requisito de leitura do HPET de 32 bits).

## M4 — Scheduler + Threads de Kernel
- Primitivas de sincronização: `SpinLock` (desativa preempção via `PerCpu.preempt_count`), `IrqSpinLock`, `Mutex`, `Semaphore` (`lib/sync.rs`).
- `WaitQueue`, `Thread`, `Process`, `TaskContext` (callee-saved + `RSP` + `CR3` + **FPU/SSE `FXSAVE`/`XSAVE`** + **`FS_BASE`**) e troca de contexto em asm (`sched/`).
- Interface `SchedulerPolicy` + Round-Robin com filas de prioridade.
- Kernel stacks alocadas com guard page não mapeada abaixo.
- **Critério de saída:** 3+ kernel threads com prioridades distintas correm preemptivamente no QEMU, demonstrando `yield`, `sleep`, exclusão mútua e preservação de estado FPU/SSE.

## M5 — Syscalls, Userspace Ring 3 e ELF Loader
Durante todo o M5, o binário de teste `user-hello` é **embutido no kernel via `include_bytes!`** (até o VFS existir no M6).

### M5a — Ring 3 + `SYSCALL`/`SYSRET` + `write`/`exit`
- Configuração `SYSCALL`/`SYSRET` + stub asm que preserva todos os registos exceto `RAX`, `RCX`, `R11`.
- Validação de ponteiros de utilizador (`mm/uaccess.rs`).
- Syscalls: `write` (consola), `exit`, `exit_group`, `getpid`, `getppid`, `gettid`, `sched_yield`, `clock_gettime`, `nanosleep`, `arch_prctl`, `set_tid_address`.
- **Critério de saída:** salta para `user-hello` em ring 3 (binário plano/embutido), imprime via `write`, valida `getpid`/`clock_gettime`, testa ponteiro inválido (`-EFAULT`) e termina com `exit(0)`.

### M5b — ELF64 Loader + `brk`/`mmap`
- Carregador ELF64 estático (com validação `W^X` e rejeição de `PT_INTERP`) e stack inicial System V (`argc`, `argv`, `envp`, `auxv`).
- Syscalls: `brk`, `mmap`, `munmap`, `mprotect`.
- **Critério de saída:** carrega `user-hello` ELF64 a partir de `include_bytes!`, aloca/liberta páginas via `brk` e `mmap`/`munmap` e valida `mprotect`.

### M5c — `fork`/`clone`/`execve`/`wait4`/`futex`
- Syscalls: `fork`, `clone`, `execve` (a partir de tabela embutida até M6), `wait4`, `futex` básico.
- **Critério de saída:** processo pai faz `fork()`, filho faz `execve()`/`exit(42)`, pai recolhe estado `42` via `wait4()`.

## M6 — VFS + `tmpfs` + `initramfs` (extraído) + `devfs`
- Core VFS (`Inode`, `Dentry`, `FileOps`, `MountTable`, resolução de paths).
- **`tmpfs` montado em `/`**; **`initramfs`** (`cpio` `newc`, módulo Limine) **extraído para `/`**, deixando a raiz gravável.
- **`devfs`** montado em `/dev`: `null`, `zero`, `console`, `tty`, `ttyS0`.
- Syscalls: `open`, `openat`, `close`, `read`, `write` (via VFS), `readv`, `writev`, `lseek`, `stat`, `fstat`, `lstat`, `newfstatat`, `access`, `fcntl`, `dup`, `dup2`, `getcwd`, `chdir`, `mkdir`, `rmdir`, `unlink`, `rename`, `readlink`, `mount`, `getdents64`, `ioctl`, `uname`, `getuid`, `geteuid`, `getgid`, `getegid`.
- **Critério de saída:** `user-hello` é carregado a partir de `/` (VFS), cria/escreve/lê/renomeia ficheiros em `/` e `/tmp`, lê `/dev/zero`, escreve em `/dev/console` e lista diretórios.

## M7 — Framework de Drivers e TTY
- `Device`, `Bus`, `Driver`, `DriverRegistry` (`drivers/registry.rs`).
- Consola linear framebuffer mapeada com **PAT WC** + fonte bitmap 8×16 + ANSI básico (`/dev/fb0`).
- Driver teclado PS/2 (IRQ1, scancode set 1, `/dev/kbd`).
- Subsistema **TTY / line discipline** (`termios`, modo canónico/raw, eco local, edição de linha, `ioctl` de `termios`, preparação para `Ctrl-C`).
- Enumeração PCI (config space, BARs, classes, IRQs) e `poll`.
- Driver `virtio-blk` (virtqueue DMA via buddy PMM, leitura/escrita de setores, `/dev/vda`).
- **Critério de saída:** QEMU lista dispositivos PCI, lê/escreve setores em `/dev/vda` e verifica integridade, inicializa teclado PS/2, TTY e framebuffer.

## M8 — IPC, Sinais e RCU (single-CPU)
- Pipes (`pipe`, `pipe2`), `SIGPIPE`/EOF, bloqueio via `WaitQueue`.
- Sinais (`rt_sigaction`, `rt_sigprocmask`, `rt_sigreturn`, `kill`, `SIGCHLD`).
- Ligação de `Ctrl-C` na line discipline do TTY ao envio de `SIGINT`.
- `setpgid`, `setsid`, `reboot`.
- Memória partilhada (`shmget`, `shmat`, `shmdt`).
- RCU simples (`lib/rcu.rs`) com API pronta para SMP.
- **Critério de saída:** em single-CPU, testa pipes entre pai/filho, entrega e handler de sinais (incluindo `Ctrl-C`→`SIGINT` via TTY), memória partilhada e `rcu_read_lock`/`synchronize_rcu`.

## M9 — SMP (Multi-Core)
- Arranque dos APs via Limine `MP` request.
- Filas de execução per-CPU, work-stealing, IPI de reschedule.
- TLB shootdown via IPI.
- Sincronização `synchronize_rcu()` cross-CPU usando contadores per-CPU de época.
- **Critério de saída:** QEMU com `-smp 4` mostra todos os 4 CPUs online, escalonamento concorrente, integridade sob contenção de locks e `synchronize_rcu` cross-CPU.

## Extensão opcional (pós-M9)
- Driver `ext2` em modo leitura.
- Copy-on-Write em `fork()`.
- Esqueleto `arch/aarch64/` para validar a portabilidade de `arch/`.
