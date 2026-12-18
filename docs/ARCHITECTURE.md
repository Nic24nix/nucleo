# Arquitetura do Kernel (`nucleo`)

> Estado: **Proposta para aprovação** (nenhum código de kernel foi escrito ainda).
> Língua da documentação: Português. Identificadores de código e ABI: Inglês.

## 1. Visão geral e objetivos

`nucleo` é o kernel monolítico e modular de um sistema operativo ao estilo Linux, escrito em **Rust `no_std`** com o mínimo indispensável de assembly (`global_asm!`).

**Alvo inicial:** `x86_64` (`x86_64-unknown-none`), com uma camada de abstração `arch/` desenhada desde o primeiro dia para permitir um futuro port para `aarch64`.

**Dentro do âmbito:** apenas o kernel (memória, interrupções, tempo, scheduler SMP, syscalls, ELF loader, VFS, framework de drivers + drivers mínimos, IPC, sincronização, logging e segurança básica) e um binário mínimo de userspace (`tests/user-hello/`) usado exclusivamente como carga de teste em ring 3.

**Fora do âmbito:** bootloader, init/PID 1 real, shell, libc, coreutils, gestor de pacotes, GUI, stack de rede TCP/IP, áudio e GPU.

### Porquê Rust `no_std` (e não C)?
- Garantias de segurança de memória e concorrência (`Send`/`Sync`, ownership) na maioria do código do kernel sem custo de runtime.
- `unsafe` explicitamente isolado, auditável e documentado com invariantes.
- Sem necessidade de runtime, alocador padrão ou libc (`#![no_std]`, `#![no_main]`).
- Build reproduzível com Cargo, `clippy` e suporte nativo a testes unitários no host para lógica pura (parser cpio, parser ELF, alocador buddy, resolução de paths).
- Assembly limitado ao que Rust não consegue expressar diretamente: entry point/stacks, recarga de segmentos (`CS`/`SS`/`TR`), `iretq`/`sysretq`, stub de entrada de interrupções/exceções, entrada de `syscall` (`swapgs`) e troca de contexto de callee-saved registers.

### Política de dependências externas
Proposta: **zero crates de terceiros** para o kernel (apenas `core` e `alloc` — este último só depois de ligar o `#[global_allocator]` no M2). Tudo o resto (spinlocks, estruturas, parsing Limine/ACPI/ELF/cpio, bitflags) é escrito explicitamente no próprio repositório para:
1. Controlo total sobre `unsafe` e layout de memória.
2. Zero APIs inventadas ou drift de versões.
3. Conformidade estrita com o requisito de implementar spinlocks, mutexes, semáforos e RCU próprios.

*(Se preferires usar crates como `bitflags` ou `limine`, confirma na aprovação.)*

---

## 2. Protocolo de arranque: decisão recomendada

O bootloader é externo. As duas opções pedidas são **Limine** e **Multiboot2**.

| Critério | **Limine (recomendado)** | Multiboot2 |
| --- | --- | --- |
| Modo de entrada (`x86_64`) | **64-bit Long Mode** com paging ativo | 32-bit Protected Mode sem paging |
| Trampoline asm no kernel | Mínimo (já em 64-bit higher-half) | Exige stub 32→64 bit + tabelas iniciais |
| Higher-Half Direct Map (HHDM) | Fornecido diretamente pelo bootloader | Kernel tem de construir |
| Portabilidade `aarch64` | Nativo (EL1/EL2, DTB/ACPI) | Orientado a x86 |
| Initramfs / cmdline / fb / ACPI | Requests declarativas simples | Tags em estrutura linear |
| Arranque SMP (APs) | Request `MP`/`SMP` nativa | IPI INIT-SIPI-SIPI manual + trampoline real-mode 16-bit |
| Compatibilidade | Limine (UEFI/BIOS ISO ou disk img) | GRUB2 / QEMU `-kernel` (apenas MB1/PVH nativo) |

**Recomendação:** adotar o **protocolo Limine** (base revision 3) como contrato primário em [boot-contract.md](file:///C:/Users/nic13/.gemini/antigravity/scratch/nucleo/docs/boot-contract.md). Para testes no QEMU, o `Makefile` usa o bootloader Limine externo apenas como ferramenta de arranque (não faz parte do kernel).

*(Se preferires Multiboot2 em vez de Limine, diz-me antes de avançarmos para o M1.)*

---

## 3. Mapa de memória virtual (`x86_64`, 4 níveis / 48-bit)

```text
0x0000_0000_0000_0000 .. 0x0000_0000_0000_0FFF   Guard page (não mapeada, apanha NULL deref)
0x0000_0000_0000_1000 .. 0x0000_7FFF_FFFF_FFFF   Espaço de utilizador (Ring 3, 128 TiB)
  ├─ 0x0000_0000_0040_0000                       Base típica ELF estático (ou PIE)
  ├─ brk/heap do utilizador                      Cresce para cima após .bss
  ├─ 0x0000_7000_0000_0000                       Região mmap (cresce conforme política)
  └─ 0x0000_7FFF_FFFF_0000 (cresce para baixo)   Stack do utilizador (guard page abaixo)

0x0000_8000_0000_0000 .. 0xFFFF_7FFF_FFFF_FFFF   Buraco não-canónico (falta de proteção geral)

0xFFFF_8000_0000_0000 .. HHDM + max_phys         HHDM (mapa direto da RAM física, RW+NX)
0xFFFF_9000_0000_0000 .. 0xFFFF_9FFF_FFFF_FFFF   Heap do kernel (buddy + slab, RW+NX)
0xFFFF_A000_0000_0000 .. 0xFFFF_AFFF_FFFF_FFFF   MMIO / dispositivos (LAPIC, IOAPIC, HPET, BARs, FB; UC/WC+NX)
0xFFFF_B000_0000_0000 .. 0xFFFF_BFFF_FFFF_FFFF   Stacks de kernel por thread (guard page não mapeada abaixo)
0xFFFF_FFFF_8000_0000 .. 0xFFFF_FFFF_FFFF_FFFF   Imagem ELF do kernel (top 2 GiB, code-model=kernel)
  ├─ .text                                       R + X (sem W)
  ├─ .rodata                                     R     (sem W, sem X)
  ├─ .data / .bss                                R + W (sem X)
  └─ .requests                                   R + W (sem X)
```

Cada processo tem o seu próprio `PML4`:
- Entradas `0..255` (metade inferior): exclusivas do processo (isolamento total).
- Entradas `256..511` (metade superior): partilhadas a partir do `PML4` mestre do kernel.

---

## 4. Diagrama de módulos e fronteira `arch/`

```mermaid
flowchart TD
    Boot["Bootloader externo (Limine)"] --> ArchBoot["arch/x86_64/boot.rs"]
    ArchBoot --> KMain["kernel_main(BootInfo)"]

    subgraph Core["Núcleo independente de arquitetura"]
        MM["mm/ (pmm, vmm, heap, uaccess)"]
        Sched["sched/ (process, thread, policy, waitqueue, smp)"]
        Syscall["syscall/ (dispatch, table, handlers)"]
        ELF["elf/ (ELF64 loader)"]
        FS["fs/ (vfs, path, tmpfs, devfs, initramfs)"]
        IPC["ipc/ (pipe, signal, shm)"]
        Drv["drivers/ (registry, serial, fb, kbd, pci, virtio-blk)"]
        Lib["lib/ (sync, rcu, log, ringbuf, bitmap, list)"]
    end

    subgraph Arch["Camada arch/ (trait/interface portável)"]
        A_CPU["cpu / trap / context"]
        A_MM["paging / AddressSpace"]
        A_IRQ["apic / ioapic / hpet / smp"]
        A_SYS["syscall entry (SYSCALL/SYSRET)"]
        A_SER["early serial (16550)"]
    end

    KMain --> Lib
    KMain --> MM
    KMain --> Sched
    KMain --> Drv
    KMain --> FS
    KMain --> ELF
    Syscall --> MM
    Syscall --> FS
    Syscall --> Sched
    Syscall --> IPC
    ELF --> MM
    ELF --> FS
    Core --> Arch
```

### Contrato de `arch/` (para futuro port `aarch64`)
`kernel/src/arch/mod.rs` re-exporta os módulos da arquitetura ativa via `#[cfg(target_arch = "...")]`:

| Módulo | Responsabilidades | x86_64 | Futuro aarch64 |
| --- | --- | --- | --- |
| `arch::boot` | Converte info de boot em `BootInfo` neutro | Requests Limine | Requests Limine / DTB |
| `arch::cpu` | `halt`, `pause`, `irq_save/restore`, `cpu_id`, `tlb_flush`, `SMEP/SMAP` | `cli/sti`, `invlpg`, `swapgs`, CR4 | `daif`, `tlbi`, `TPIDR_EL1`, `PAN` |
| `arch::trap` | Frame de exceção/interrupção e info de page fault | GDT, IDT, TSS (IST), `CR2` | VBAR_EL1, `ESR_EL1`, `FAR_EL1` |
| `arch::mm` | `PageTable`, `PageFlags`, `AddressSpace` | 4 níveis (PML4), NX/PCD/PWT | TTBR0/TTBR1, 4 níveis, UXN/PXN |
| `arch::irq` | Controlador de interrupções, timer e IPI | ACPI MADT, LAPIC, IOAPIC, HPET | GICv2/v3, Generic Timer |
| `arch::context` | `TaskContext`, troca de contexto, salto para ring 3 | callee-saved + `RSP` + `CR3` | callee-saved + `SP` + `TTBR0` |
| `arch::syscall` | Entrada de syscall e marshaling `SyscallArgs` | `SYSCALL/SYSRET` + MSRs | `SVC #0` |
| `arch::serial` | Consola série precoce (antes do framework de drivers) | UART 16550 (I/O ports) | PL011 (MMIO) |
| `arch::smp` | Descoberta e arranque de CPUs secundárias (APs) | Limine MP / SIPI | Limine MP / PSCI |

---

## 5. Desenho de cada subsistema

### 5.1 Entrada e inicialização (`arch/x86_64/`)
1. Entry point `_start` (símbolo ELF de entrada): garante stack de boot válida e alinhada a 16 bytes, `cld`, chama `arch::boot::parse()` e entra em `kernel_main(&boot_info)`.
2. Early serial (16550 em `0x3F8`, 115200 8N1) inicializado antes de qualquer outra coisa para garantir logs e panics visíveis.
3. GDT por CPU (ordem exigida por `SYSRET`):
   - `0x00`: Null
   - `0x08`: Kernel Code (64-bit, ring 0)
   - `0x10`: Kernel Data (ring 0)
   - `0x18`: User Data (ring 3)
   - `0x20`: User Code (64-bit, ring 3)
   - `0x28`: TSS (16 bytes, 2 slots GDT)
4. TSS por CPU: `RSP0` atualizado na troca de thread para apontar para o topo da kernel stack da thread atual; `IST1` (Double Fault), `IST2` (NMI), `IST3` (Machine Check) com stacks dedicadas e guard pages.
5. IDT: vetores `0..31` (exceções com dump de registos e `CR2` para `#PF`), `32..239` (IRQs de dispositivos via IOAPIC e timer), `240..254` (IPIs SMP: reschedule, TLB shootdown, panic stop), `255` (spurious APIC).

### 5.2 Gestão de memória (`mm/`)
- **`memmap.rs`**: normaliza o memory map do bootloader (funde regiões contíguas, ordena, filtra zonas utilizáveis vs reservadas/ACPI/MMIO/kernel/initramfs).
- **`pmm.rs` (Physical Memory Manager)**: alocador de frames físicos **buddy** (ordens `0..11`, isto é, 4 KiB até 8 MiB contíguos). Suporta alocação de página única para paging e blocos contíguos DMA para `virtio-blk`. Protegido por `IrqSpinLock`. Contabiliza frames livres/usados.
- **`vmm.rs` (Virtual Memory Manager)**:
  - Constrói novo `PML4` mestre do kernel com permissões estritas **W^X** (`NX` ativo via `IA32_EFER.NXE`): `.text` RX, `.rodata` R, `.data/.bss` RW+NX, HHDM RW+NX, MMIO RW+NX+UC/WC.
  - Abstração `AddressSpace` por processo com lista de `VmArea` (VMA: intervalo, flags R/W/X/USER, tipo: anónimo, file-backed, shm, guard, stack).
  - Suporte a `fork` (cópia ansiosa no M5; Copy-on-Write opcional em refatoração futura).
  - TLB shootdown via IPI quando um `unmap`/`mprotect` afeta múltiplos CPUs (M8).
- **`heap.rs`**: alocador de kernel em duas camadas:
  - **Slab caches** para objetos pequenos (`16, 32, 64, 128, 256, 512, 1024, 2048` bytes).
  - Alocações maiores (`> 2048` bytes) delegadas diretamente ao buddy/VMM na região `0xFFFF_9000_0000_0000`.
  - Integra com `#[global_allocator]` para habilitar `alloc::boxed::Box`, `Vec`, `String`, `Arc`, `BTreeMap` no kernel.
- **`uaccess.rs`**: acesso seguro à memória do utilizador:
  - `validate_user_range(addr, len, perms)`: rejeita overflow, endereço nulo, qualquer byte `>= USER_MAX`, ou páginas não mapeadas / sem permissão.
  - `copy_from_user`, `copy_to_user`, `copy_cstr_from_user`: copiam sempre para buffers de kernel antes de interpretar (previne TOCTOU entre threads); respeitam `SMAP` via `stac`/`clac` quando disponível.

### 5.3 Interrupções e tempo (`arch/x86_64/acpi.rs`, `apic.rs`, `hpet.rs`)
- Desativa o PIC legado 8259 (mask `0xFF` após remap para evitar colisões com exceções).
- Parse de ACPI (RSDP → RSDT/XSDT → MADT e HPET): descobre endereço base do LAPIC, IOAPIC(s), IRQ source overrides e IDs APIC dos CPUs.
- **Relógio monotónico:** HPET (contador principal de frequência fixa em femtosegundos/tick), com fallback para TSC calibrado via PIT caso HPET não exista. Exposto via `time::monotonic_ns()`.
- **Timer preemptivo:** LAPIC timer por CPU em modo oneshot ou periódico (calibrado contra HPET/PIT), a disparar a `100 Hz` (tick de 10 ms; configurável).

### 5.4 Scheduler e SMP (`sched/`)
- **`Process`**: `pid`, `ppid`, `pgid`, `AddressSpace`, tabela de file descriptors (`FdTable`), `cwd`, tabela de sinais, estado (`Alive`, `Zombie(exit_code)`), lista de threads filhas, espera de `wait4`.
- **`Thread`**: `tid`, ponteiro para `Process` (ou `None` para kernel threads), kernel stack alocada com guard page, `TaskContext`, prioridade (`0..=39`, sendo `0` mais alta), `time_slice`, estado (`Ready`, `Running`, `Blocked`, `Exited`), `cpu_affinity`.
- **Política plugável:** trait `SchedulerPolicy` (`enqueue`, `pick_next`, `on_tick`, `on_block`, `rebalance`). Implementação inicial: **Round-Robin com filas de prioridade** (multi-level priority round-robin). Deixa a interface pronta para MLFQ ou CFS sem reescrever o core do scheduler.
- **SMP (M8):**
  - Bloco `PerCpu` indexado via `GS_BASE` (kernel) / `KERNEL_GS_BASE` (user): `cpu_id`, `apic_id`, `current_thread`, `idle_thread`, `run_queue`, `tss`, `kernel_rsp_scratch`, `rcu_quiescent_count`, `preempt_count`.
  - Arranque dos APs via Limine MP request (em alternativa SIPI se Multiboot2).
  - Balanceamento simples (work-stealing quando uma fila fica vazia) + IPI de reschedule.

### 5.5 Syscalls (`syscall/` e `arch/x86_64/syscall.rs`)
- Mecanismo nativo `SYSCALL`/`SYSRETQ` configurado via MSRs `IA32_EFER.SCE`, `IA32_STAR`, `IA32_LSTAR`, `IA32_FMASK` (mascara `IF` e `DF` na entrada).
- Stub de entrada: `swapgs`, guarda `RSP` do user, troca para `PerCpu.current_kernel_rsp`, guarda registos do caller, reconstrói `TrapFrame`, chama `syscall_dispatch(nr, args)`.
- Convenção de registos estilo Linux x86_64: `rax` = número, args = `rdi, rsi, rdx, r10, r8, r9`, retorno = `rax` (`-errno` em caso de erro).
- Tabela completa e estável documentada em [syscall-abi.md](file:///C:/Users/nic13/.gemini/antigravity/scratch/nucleo/docs/syscall-abi.md).

### 5.6 Carregador ELF (`elf/`)
- Suporta `ELF64`, little-endian, `ET_EXEC` (e `ET_DYN` PIE estático), `EM_X86_64` (arquitetura verificada via `arch`).
- Validação rigorosa antes de mapear: bounds checking sem overflow, `p_align` potência de 2, `p_filesz <= p_memsz`, segmentos dentro do espaço de utilizador, **W^X** (rejeita segmentos `PF_W | PF_X`).
- Rejeita `PT_INTERP` com erro claro (`ENOEXEC`/`ENOSYS`, pois não há dynamic linker nem libc no kernel).
- Preenche páginas com zeros para `p_memsz > p_filesz` (`.bss`).
- Constrói a stack inicial System V AMD64: `argc`, `argv[]`, `NULL`, `envp[]`, `NULL`, `auxv[]` (`AT_PHDR`, `AT_PHENT`, `AT_PHNUM`, `AT_PAGESZ`, `AT_ENTRY`, `AT_UID`, `AT_NULL`).
- Transição para ring 3 via `iretq` no arranque do primeiro processo (`execve` inicial) ou via `sysretq` no retorno de `execve`.

### 5.7 VFS (`fs/`)
- Traits centrais: `Filesystem`, `Inode`, `FileOps`, `Dentry`, `MountTable`.
- Tipos de inode: `Regular`, `Directory`, `CharDevice`, `BlockDevice`, `Symlink`, `Pipe`.
- Resolução de caminhos POSIX (absolutos, relativos ao `cwd`, `.`, `..`, travessia de mount points, limite de symlinks contra loops).
- Backends obrigatórios:
  1. **`initramfs`** (formato `cpio` `newc`, só leitura, montado em `/` inicialmente ou extraído para `tmpfs`).
  2. **`tmpfs`** (em memória, leitura e escrita, ficheiros e diretórios).
  3. **`devfs`** (montado em `/dev`: `null`, `zero`, `console`, `tty`, `kbd`, `fb0`, `vda`).
- *Opcional:* `ext2` só em modo leitura (não bloqueante para aceitação).

### 5.8 Framework de drivers (`drivers/`)
- Modelo: `Bus` (`Platform`, `Pci`), `Device` (id, nome, recursos BAR/IRQ, dados específicos), `Driver` (`name`, `probe(dev) -> Result<Box<dyn DeviceInstance>>`).
- `DriverRegistry`: regista drivers e faz match/probe automático durante a enumeração de barramentos.
- Drivers mínimos:
  - **`serial`** (UART 16550): TX com spinlock, RX via IRQ4 + ring buffer (expõe `/dev/ttyS0` e backend de `klog`).
  - **`framebuffer`** (linear RGB via BootInfo): renderização de texto com fonte bitmap 8×16 embutida + subconjunto ANSI básico (limpar ecrã, cores, cursor); expõe `/dev/fb0` (info/write).
  - **`ps2_kbd`** (i8042, IRQ1): descodificação scancode set 1 (Shift/Ctrl/Alt/Caps), ring buffer de teclas/caracteres, expõe `/dev/kbd` e alimenta `/dev/console`.
  - **`pci`**: enumeração por config space (`0xCF8`/`0xCFC`; ECAM via ACPI MCFG como melhoria), decodificação de Vendor/Device/Class/BARs/IRQ.
  - **`virtio_blk`**: driver VirtIO sobre PCI (suporte legacy/modern transport), virtqueues em RAM DMA contígua (buddy PMM), pedidos síncronos/IRQ-driven de leitura/escrita de setores de 512 B; regista dispositivo de bloco exposto como `/dev/vda`.

### 5.9 IPC (`ipc/`)
- **Pipes:** buffer circular de kernel (ex.: 64 KiB), contadores de leitores/escritores, `WaitQueue` para bloqueio em leitura/escrita, EOF quando `writers == 0`, `EPIPE` + `SIGPIPE` quando `readers == 0`.
- **Sinais:** máscara de pendentes e bloqueados por thread, tabela de ações por processo (`SIG_DFL`, `SIG_IGN`, handler em userspace), entrega segura na saída de syscall/interrupção (monta `ucontext`/frame na stack do utilizador com trampoline que invoca `rt_sigreturn`). `SIGKILL` e `SIGSTOP` não podem ser capturados nem bloqueados. `SIGCHLD` automático ao terminar um filho.
- **Memória partilhada:** `ShmObject` com ID/chave, tamanho alinhado a páginas, lista de frames físicos com contagem de referências; mapeável em vários `AddressSpace` via `shmget`/`shmat`/`shmdt`.

### 5.10 Sincronização (`lib/sync.rs`, `lib/rcu.rs`)
- `SpinLock<T>`: lock baseado em ticket (justo, sem starvation) com `core::hint::spin_loop()`.
- `IrqSpinLock<T>`: desativa interrupções locais antes de adquirir e restaura o estado anterior no drop (obrigatório para locks partilhados com handlers de IRQ).
- `Mutex<T>`: lock bloqueante com `WaitQueue` (apenas em contexto de thread).
- `Semaphore`: contador atómico + `WaitQueue`.
- **RCU simples:** `rcu_read_lock()` / `rcu_read_unlock()` (incrementa/desativa preempção + contador local de leitores), `synchronize_rcu()` (espera por um estado quiescente em cada CPU — troca de contexto ou idle — usando contadores per-CPU de época).

### 5.11 Logging (`lib/log.rs`)
- Macro `klog!` / `printk!` com níveis `ERROR`, `WARN`, `INFO`, `DEBUG`, `TRACE` (filtro em tempo de execução/compilação).
- Prefixo com timestamp monotónico e CPU: `[  0.004120][cpu0][INFO ] ...`.
- Buffer circular global de 64 KiB (`dmesg`-like), protegido por `IrqSpinLock` (com modo lock-free/try_lock no `panic_handler` para nunca fazer deadlock ao imprimir um panic).
- Múltiplos sinks: serial (sempre) e consola framebuffer (quando inicializada).

### 5.12 Segurança básica
- Separação estrita Ring 0 / Ring 3.
- `W^X` em todas as páginas de kernel e utilizador (`NX` ligado).
- `SMEP` e `SMAP` ativados quando suportados por `CPUID`.
- Guard pages não mapeadas abaixo de cada kernel stack, stacks IST e stack de utilizador.
- Proteção de stack: verificação de limites nativa de Rust, red-zone desativada em `x86_64-unknown-none`, canário de stack opcional (a avaliar consoante toolchain stable vs nightly).
- Validação obrigatória de ponteiros de utilizador em todas as syscalls (`uaccess`).

---

## 6. Estratégia de build, testes e CI local

- **Build:** Cargo workspace (`Cargo.toml` na raiz) + `Makefile` com alvos: `build`, `run` (QEMU com serial em stdio), `run-headless`, `test` (unit + QEMU smoke tests), `clippy`, `fmt`, `doc`, `clean`.
- **Testes unitários no host:** lógica independente de hardware (bitmap, buddy, ringbuf, cpio parser, ELF validator, path resolution) compilada e testada com `cargo test` no target do host.
- **Testes de integração no QEMU:** script em `tests/qemu/` que arranca o kernel no QEMU com timeout, captura a porta série e valida as linhas esperadas de cada milestone (M1..M8).
- **Critérios de qualidade:** zero warnings em `cargo build`, `cargo clippy -- -D warnings` limpo, e comentário `// SAFETY: <invariante>` acima de cada bloco `unsafe`.

---

## 7. Questões abertas para a tua aprovação

Antes de iniciar o M1, confirma por favor:
1. **Protocolo de boot:** aprovas **Limine** (recomendado) ou preferes **Multiboot2**?
2. **Dependências:** aprovas **zero crates externas** no kernel (implementação própria completa)?
3. **Alocador físico:** aprovas **buddy** desde o M2 (mais simples para DMA do `virtio-blk` no M7) ou preferes bitmap no M2 + buddy depois?
4. **Toolchain nesta máquina:** verifica a nota no final da mensagem sobre ferramentas que precisamos instalar (QEMU, target `x86_64-unknown-none`, etc.).
5. **Driver `ext2` (read-only):** queres deixá-lo fora por agora ou incluí-lo como extra após o M8?
