# Arquitetura do Kernel (`nucleo`)

> Estado: **Aprovada com revisões** (Limine Base Rev. 3, zero crates externas salvo exceção justificada, buddy desde M2, `ext2` opcional pós-M9, WSL para build/QEMU).
> Língua da documentação: Português. Identificadores de código e ABI: Inglês.

## 1. Visão geral e objetivos

`nucleo` é o kernel monolítico e modular de um sistema operativo ao estilo Linux, escrito em **Rust `no_std`** com o mínimo indispensável de assembly (`global_asm!`).

**Alvo inicial:** `x86_64` (`x86_64-unknown-none`), com uma camada de abstração `arch/` desenhada desde o primeiro dia para permitir um futuro port para `aarch64`.

**Dentro do âmbito:** apenas o kernel (memória, interrupções, tempo, scheduler, syscalls, ELF loader, VFS, framework de drivers + drivers mínimos, TTY/line discipline, IPC, sinais, SMP, sincronização, logging e segurança básica) e um binário mínimo de userspace (`tests/user-hello/`) usado exclusivamente como carga de teste em ring 3.

**Fora do âmbito:** bootloader, init/PID 1 real, shell, libc, coreutils, gestor de pacotes, GUI, stack de rede TCP/IP, áudio e GPU.

### Porquê Rust `no_std` (e não C)?
- Garantias de segurança de memória e concorrência (`Send`/`Sync`, ownership) na maioria do código do kernel sem custo de runtime.
- `unsafe` explicitamente isolado, auditável e documentado com invariantes (`// SAFETY: ...`).
- Sem necessidade de runtime, alocador padrão ou libc (`#![no_std]`, `#![no_main]`).
- Build reproduzível com Cargo, `clippy` e suporte nativo a testes unitários no host para lógica pura (parser cpio, parser ELF, alocador buddy, resolução de paths).
- Assembly limitado ao que Rust não consegue expressar diretamente: `_start`/troca para stack própria, recarga de segmentos (`CS`/`SS`/`TR`), `iretq`/`sysretq`, stubs de entrada de interrupções/exceções, entrada de `syscall` (`swapgs`) e troca de contexto.

### Política de dependências externas
**Zero crates de terceiros** para o kernel (apenas `core` e `alloc` — este último ligado ao `#[global_allocator]` no M2). Qualquer exceção futura terá de ser explicitamente justificada e aprovada.

---

## 2. Protocolo de arranque

O bootloader é externo. Adotamos o **protocolo Limine — Base Revision 3** como contrato primário em [boot-contract.md](boot-contract.md).

- Entra diretamente em **64-bit Long Mode** com paging ativo (4 níveis pedido explicitamente via `LIMINE_PAGING_MODE_REQUEST`).
- Fornece HHDM, memory map, endereço do kernel, cmdline, módulos (`initramfs`), framebuffer, RSDP (endereço físico em Rev. 3) e `MP` request para SMP (M9).
- Para testes no QEMU, o `Makefile` utiliza o bootloader Limine externo apenas como ferramenta de arranque (não faz parte do kernel).

---

## 3. Mapa de memória virtual (`x86_64`, 4 níveis / 48-bit)

> **Regra crítica:** o kernel **nunca** faz hardcode do offset da HHDM. O offset é sempre lido em runtime a partir de `hhdm_request.response.offset` (pois depende do modo de paging e da implementação do bootloader). Os valores de kernel space abaixo (exceto o offset dinâmico da HHDM) são o layout lógico gerido pelo VMM do kernel.

```text
0x0000_0000_0000_0000 .. 0x0000_0000_0000_0FFF   Guard page (não mapeada, apanha NULL deref)
0x0000_0000_0000_1000 .. 0x0000_7FFF_FFFF_FFFF   Espaço de utilizador (Ring 3, 128 TiB)
  ├─ 0x0000_0000_0040_0000                       Base típica ELF estático (ou PIE)
  ├─ brk/heap do utilizador                      Cresce para cima após .bss
  ├─ 0x0000_7000_0000_0000                       Região mmap (cresce conforme política)
  └─ 0x0000_7FFF_FFFF_0000 (cresce para baixo)   Stack do utilizador (guard page abaixo)

0x0000_8000_0000_0000 .. 0xFFFF_7FFF_FFFF_FFFF   Buraco não-canónico (falta #GP)

hhdm_offset + phys                               HHDM (offset lido em runtime da response Limine; RW+NX)
0xFFFF_9000_0000_0000 .. 0xFFFF_9FFF_FFFF_FFFF   Heap do kernel (buddy + slab, RW+NX)
0xFFFF_A000_0000_0000 .. 0xFFFF_AFFF_FFFF_FFFF   MMIO / dispositivos (ACPI, LAPIC, IOAPIC, HPET, BARs, FB; UC/WC+NX)
0xFFFF_B000_0000_0000 .. 0xFFFF_BFFF_FFFF_FFFF   Stacks de kernel por thread (guard page não mapeada abaixo)
0xFFFF_FFFF_8000_0000 .. 0xFFFF_FFFF_FFFF_FFFF   Imagem ELF do kernel (top 2 GiB, code-model=kernel)
  ├─ .text                                       R + X (sem W)
  ├─ .rodata                                     R     (sem W, sem X)
  ├─ .data / .bss                                R + W (sem X)
  └─ .limine_requests                            R + W (sem X)
```

Nota sobre **Limine Base Rev. 3**: a HHDM inicial do bootloader só mapeia `Usable`, `BootloaderReclaimable`, `ExecutableAndModules` e `Framebuffer`. O kernel mapeia explicitamente tabelas ACPI (`ACPI_RECLAIMABLE` / `ACPI_NVS`), `LAPIC`, `IOAPIC`, `HPET` e BARs PCI na região de MMIO.

Cada processo tem o seu próprio `PML4`:
- Entradas `0..255` (metade inferior): exclusivas do processo (isolamento total).
- Entradas `256..511` (metade superior): partilhadas a partir do `PML4` mestre do kernel.

---

## 4. Diagrama de módulos e fronteira `arch/`

```mermaid
flowchart TD
    Boot["Bootloader externo (Limine Rev. 3)"] --> ArchBoot["arch/x86_64/boot.rs"]
    ArchBoot --> KMain["kernel_main(&BootInfo)"]

    subgraph Core["Núcleo independente de arquitetura"]
        MM["mm/ (memmap, pmm, vmm, heap, uaccess)"]
        Sched["sched/ (process, thread, policy, waitqueue, percpu)"]
        Syscall["syscall/ (dispatch, table, handlers)"]
        ELF["elf/ (ELF64 loader)"]
        FS["fs/ (vfs, path, tmpfs, devfs, initramfs)"]
        IPC["ipc/ (pipe, signal, shm)"]
        Drv["drivers/ (registry, serial, fb, kbd, tty, pci, virtio-blk)"]
        Lib["lib/ (sync, rcu, log, ringbuf, bitmap, list)"]
    end

    subgraph Arch["Camada arch/ (interface portável)"]
        A_CPU["cpu / trap / context (GPR + FPU/SSE + FS_BASE)"]
        A_MM["paging / PAT / AddressSpace"]
        A_IRQ["acpi / apic / ioapic / hpet / smp"]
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
| `arch::boot` | Converte info de boot em `BootInfo` neutro | Requests Limine Rev. 3 | Requests Limine / DTB |
| `arch::cpu` | `halt`, `pause`, `irq_save/restore`, `cpu_id`, `percpu`, `tlb_flush`, `SMEP/SMAP`, `PAT` | `cli/sti`, `invlpg`, `swapgs`, `CR4`, `IA32_PAT` | `daif`, `tlbi`, `TPIDR_EL1`, `PAN`, `MAIR_EL1` |
| `arch::trap` | Frame de exceção/interrupção e info de page fault | GDT, IDT, TSS (IST), `CR2` | `VBAR_EL1`, `ESR_EL1`, `FAR_EL1` |
| `arch::mm` | `PageTable`, `PageFlags`, `AddressSpace`, `CacheMode` (WB/UC/WC) | 4 níveis (PML4), NX/PCD/PWT/PAT | TTBR0/TTBR1, 4 níveis, UXN/PXN |
| `arch::irq` | Controlador de interrupções, timer e IPI | ACPI MADT, LAPIC, IOAPIC, HPET | GICv2/v3, Generic Timer |
| `arch::context` | `TaskContext`, troca de contexto (GPR, FPU/SSE, `FS_BASE`), salto ring 3 | callee-saved + `RSP` + `CR3` + `FXSAVE`/`XSAVE` + `FS_BASE` | callee-saved + `SP` + `TTBR0` + NEON + `TPIDR_EL0` |
| `arch::syscall` | Entrada de syscall e marshaling `SyscallArgs` | `SYSCALL/SYSRET` + MSRs | `SVC #0` |
| `arch::serial` | Consola série precoce (antes do framework de drivers) | UART 16550 (I/O ports) | PL011 (MMIO) |
| `arch::smp` | Descoberta e arranque de CPUs secundárias (APs) | Limine MP / SIPI | Limine MP / PSCI |

---

## 5. Desenho de cada subsistema

### 5.1 Entrada e inicialização (`arch/x86_64/`)
1. Entry point `_start` (símbolo ELF de entrada): à entrada Limine tem um endereço de retorno `0` empurrado na stack (`RSP % 16 == 8`). `_start` executa `cli`, `cld`, carrega a **stack própria de boot do kernel alinhada a 16 bytes**, e chama `kernel_main_entry()`.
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
- **`memmap.rs`**: normaliza e **copia** o memory map do bootloader para armazenamento próprio do kernel (funde regiões contíguas, ordena, filtra zonas utilizáveis vs reservadas/ACPI/MMIO/kernel/initramfs).
- **`pmm.rs` (Physical Memory Manager)**: alocador de frames físicos **buddy** desde o M2 (ordens `0..11`, 4 KiB até 8 MiB contíguos). Suporta alocação de página única para paging e blocos contíguos DMA para `virtio-blk`. Protegido por `IrqSpinLock`.
- **`vmm.rs` (Virtual Memory Manager)**:
  - Configura `IA32_PAT` (MSR `0x277`) para disponibilizar **Write-Combining (WC)** (ex.: entrada `PA4` = `0x01`) usado no mapeamento do framebuffer.
  - Constrói novo `PML4` mestre do kernel com permissões estritas **W^X** (`NX` ativo via `IA32_EFER.NXE`): `.text` RX, `.rodata` R, `.data/.bss` RW+NX, HHDM RW+NX, MMIO RW+NX+UC, Framebuffer RW+NX+WC.
  - Só reclama `BootloaderReclaimable` **depois** de: (1) estar na `PML4` e stack próprias, e (2) ter copiado memory map, metadados/info do framebuffer e módulos (`initramfs`).
  - Abstração `AddressSpace` por processo com lista de `VmArea` (VMA: intervalo, flags R/W/X/USER, tipo: anónimo, file-backed, shm, guard, stack).
  - Suporte a `fork` (cópia ansiosa no M5c; Copy-on-Write opcional pós-M9).
  - TLB shootdown via IPI quando `unmap`/`mprotect` afeta múltiplos CPUs (M9).
- **`heap.rs`**: alocador de kernel em duas camadas:
  - **Slab caches** para objetos pequenos (`16, 32, 64, 128, 256, 512, 1024, 2048` bytes).
  - Alocações maiores (`> 2048` bytes) delegadas ao buddy/VMM na região `0xFFFF_9000_0000_0000`.
  - Ligado a `#[global_allocator]` para habilitar `alloc`.
- **`uaccess.rs`**: acesso seguro à memória do utilizador:
  - `validate_user_range(addr, len, perms)`: rejeita overflow, endereço nulo, qualquer byte `>= USER_MAX`, páginas não mapeadas ou sem permissão.
  - `copy_from_user`, `copy_to_user`, `copy_cstr_from_user`: copiam sempre para buffers de kernel antes de interpretar (previne TOCTOU); respeitam `SMAP` via `stac`/`clac`.

### 5.3 Interrupções e tempo (`arch/x86_64/acpi.rs`, `apic.rs`, `hpet.rs`)
- Desativa o PIC legado 8259 (remap + mask `0xFF`).
- Mapeia explicitamente RSDP (recebido como **endereço físico** em Limine Rev. 3) e as tabelas ACPI antes de ler: RSDP → RSDT/XSDT → MADT e HPET.
- Mapeia explicitamente `LAPIC`, `IOAPIC(s)` e `HPET` como MMIO (`UC + NX`).
- **Relógio monotónico:** HPET (frequência fixa em femtosegundos/tick), com fallback para TSC calibrado via PIT. Exposto via `time::monotonic_ns()`.
- **Timer preemptivo:** LAPIC timer em modo oneshot ou periódico (calibrado contra HPET/PIT), tick base de `10 ms` (100 Hz).

### 5.4 Estrutura `PerCpu`, Scheduler e SMP (`sched/`)
- **`PerCpu`** introduzida já no **M3/M4** (com 1 CPU, BSP), indexada via `GS_BASE` (kernel) / `KERNEL_GS_BASE` (user):
  - `cpu_id`, `apic_id`
  - `current_thread`
  - `idle_thread`
  - `preempt_count` (**incrementado por spinlocks** e decrementado ao libertar — impede preempção em secções críticas!)
  - `kernel_rsp_scratch` (para `SYSCALL`)
  - `tss`
  - `run_queue`
  - `rcu_quiescent_count`
- **`Process`**: `pid`, `ppid`, `pgid`, `sid`, `uid`/`euid`/`gid`/`egid`, `AddressSpace`, tabela de file descriptors (`FdTable`), `cwd`, tabela de sinais, estado (`Alive`, `Zombie(exit_code)`), espera de `wait4`.
- **`Thread`**: `tid`, `Process` (ou `None` para kernel threads), kernel stack com guard page, `TaskContext`, área alinhada a 16/64 bytes para estado **FPU/SSE (`FXSAVE`/`FXRSTOR`, extensível para `XSAVE`/`XRSTOR`)**, **`fs_base`** (TLS via `arch_prctl(ARCH_SET_FS)`), prioridade (`0..=39`, `0` = mais alta), `time_slice`, estado (`Ready`, `Running`, `Blocked`, `Exited`).
- **Troca de contexto:** guarda/restaura registos callee-saved, `RSP`, `CR3`, `TSS.RSP0`, `FS_BASE` (`IA32_FS_BASE`) e estado FPU/SSE (`FXSAVE`/`FXRSTOR` ou `XSAVE`/`XRSTOR` se suportado).
- **Política plugável:** trait `SchedulerPolicy` (`enqueue`, `pick_next`, `on_tick`, `on_block`, `rebalance`). Implementação inicial: **Round-Robin com filas de prioridade**.
- **SMP (M9):** arranque de APs via Limine `MP` request, filas per-CPU, work-stealing, IPI de reschedule e TLB shootdown.

### 5.5 Syscalls (`syscall/` e `arch/x86_64/syscall.rs`)
- `SYSCALL`/`SYSRETQ` via MSRs `IA32_EFER.SCE`, `IA32_STAR`, `IA32_LSTAR`, `IA32_FMASK` (mascara `IF` e `DF`).
- Stub de entrada: `swapgs`, guarda `RSP` do user, troca para `PerCpu.kernel_rsp`, **guarda todos os registos do utilizador** (`TrapFrame`), chama `syscall_dispatch(nr, args)`.
- Na saída, restaura **TODOS** os registos exceto `RAX` (valor de retorno), `RCX` (usado por `SYSRET` para `RIP`) e `R11` (usado por `SYSRET` para `RFLAGS`).
- Tabela completa, códigos `errno` (`-4095..-1`) e layouts Linux x86_64 documentados em [syscall-abi.md](syscall-abi.md).

### 5.6 Carregador ELF (`elf/`)
- Suporta `ELF64`, little-endian, `ET_EXEC` (e `ET_DYN` PIE estático), `EM_X86_64`.
- Validação rigorosa: bounds checking sem overflow, `p_align` potência de 2, `p_filesz <= p_memsz`, segmentos dentro do espaço de utilizador, **W^X** (rejeita `PF_W | PF_X`).
- Rejeita `PT_INTERP` com `-ENOEXEC` (sem dynamic linker no kernel).
- Zero-fill para `.bss` (`p_memsz > p_filesz`).
- Constrói a stack inicial System V AMD64 (`argc`, `argv[]`, `NULL`, `envp[]`, `NULL`, `auxv[]`).
- No M5 (a/b/c), `user-hello` é embutido no kernel via `include_bytes!`; a partir do M6 é carregado de `/` (via VFS).

### 5.7 VFS (`fs/`)
- Traits centrais: `Filesystem`, `Inode`, `FileOps`, `Dentry`, `MountTable`.
- Tipos de inode: `Regular`, `Directory`, `CharDevice`, `BlockDevice`, `Symlink`, `Pipe`.
- Resolução de caminhos POSIX (absolutos, relativos ao `cwd`, `.`, `..`, mount traversal, limite de symlinks contra loops).
- Arranque do root filesystem: **monta `tmpfs` em `/` e extrai o `initramfs` (`cpio` `newc`) para dentro dele**, deixando `/` **gravável** (o parser `cpio` lê o módulo Limine e cria diretórios/ficheiros no `tmpfs`; depois os buffers temporários podem ser libertados se desejado).
- **`devfs`** montado em `/dev`: `null`, `zero`, `console`, `tty`, `ttyS0`, `kbd`, `fb0`, `vda`.
- *Opcional pós-M9:* `ext2` só em modo leitura.

### 5.8 Framework de drivers e TTY (`drivers/`)
- Modelo: `Bus` (`Platform`, `Pci`), `Device`, `Driver`, `DriverRegistry`.
- Drivers mínimos:
  - **`serial`** (UART 16550): TX com `IrqSpinLock`, RX via IRQ4 + ring buffer (`/dev/ttyS0`).
  - **`framebuffer`** (linear RGB via BootInfo): mapeado com **PAT Write-Combining (WC)** + `NX`; fonte bitmap 8×16 + ANSI básico (`/dev/fb0`).
  - **`ps2_kbd`** (i8042, IRQ1): scancode set 1, ring buffer (`/dev/kbd`).
  - **`tty`** (line discipline): modos canónico/raw (`termios`), eco local, edição básica de linha (`BS`/`DEL`, `CR→NL`), geração de sinal `SIGINT` em `Ctrl-C` (ligado ao subsistema de sinais no M8). Exposto em `/dev/console` e `/dev/tty`.
  - **`pci`**: enumeração config space (`0xCF8`/`0xCFC`; ECAM via ACPI MCFG como melhoria), BARs e IRQs.
  - **`virtio_blk`**: VirtIO-PCI, virtqueues em DMA contígua (buddy PMM), leitura/escrita de setores de 512 B (`/dev/vda`).

### 5.9 IPC e Sinais (`ipc/`) — M8 (single-CPU)
- **Pipes (`pipe`/`pipe2`):** buffer circular de kernel (64 KiB), contadores de leitores/escritores, `WaitQueue`, EOF quando `writers == 0`, `EPIPE` + `SIGPIPE` quando `readers == 0`.
- **Sinais:** máscara de pendentes e bloqueados, tabela `sigaction` (`SIG_DFL`, `SIG_IGN`, handler user), entrega segura com frame na stack do utilizador e `rt_sigreturn`. `SIGKILL`/`SIGSTOP` uncatchable. `SIGCHLD` na morte de filhos; `SIGINT` via TTY `Ctrl-C`.
- **Memória partilhada:** `ShmObject` com frames físicos refcounted (`shmget`/`shmat`/`shmdt`).

### 5.10 Sincronização (`lib/sync.rs`, `lib/rcu.rs`)
- `SpinLock<T>`: lock baseado em ticket que **desativa preempção** (`PerCpu::preempt_inc()` / `preempt_dec()`), evitando deadlock por reentrada do scheduler.
- `IrqSpinLock<T>`: desativa interrupções locais (`IF`) **e** preempção, restaurando o estado anterior no drop.
- `Mutex<T>`: lock bloqueante com `WaitQueue` (apenas contexto de thread, nunca em IRQ ou com spinlock adquirido).
- `Semaphore`: contador atómico + `WaitQueue`.
- **RCU simples:** `rcu_read_lock()` / `rcu_read_unlock()` (incrementa contador local + desativa preempção) e `synchronize_rcu()` (espera por estado quiescente nos CPUs; trivial em single-CPU no M8, completo cross-CPU no M9).

### 5.11 Logging (`lib/log.rs`)
- Macro `klog!` / `printk!` com níveis `ERROR`, `WARN`, `INFO`, `DEBUG`, `TRACE`.
- Prefixo com timestamp monotónico e CPU: `[  0.004120][cpu0][INFO ] ...`.
- Buffer circular global de 64 KiB, protegido por `IrqSpinLock` (modo try_lock/lock-free no `panic_handler`).
- Múltiplos sinks: serial (sempre) e consola framebuffer (quando inicializada).

### 5.12 Segurança básica
- Separação estrita Ring 0 / Ring 3.
- `W^X` em todas as páginas de kernel e utilizador (`NX` ligado).
- `SMEP` e `SMAP` ativados quando suportados por `CPUID`.
- Guard pages não mapeadas abaixo de cada kernel stack, stacks IST e stack de utilizador.
- Proteção de stack: red-zone desativada em `x86_64-unknown-none`, verificação de limites Rust.
- Validação obrigatória de ponteiros de utilizador em todas as syscalls (`uaccess`).

---

## 6. Estratégia de build e testes

- **Build:** Cargo workspace (`Cargo.toml` na raiz) + `Makefile` com alvos `build`, `run`, `run-headless`, `test`, `clippy`, `fmt`, `clean`.
- **Ambiente de build/QEMU:** WSL (Linux) conforme aprovado; no momento em que este plano foi aprovado, `wsl --list --verbose` reportou que ainda não há distribuição WSL instalada nesta máquina (detalhes no relatório do M1).
- **Testes unitários no host:** lógica pura (bitmap, buddy, ringbuf, cpio, ELF validator, path resolution) com `cargo test`.
- **Testes no QEMU:** script em `tests/qemu/` que arranca o kernel no QEMU com timeout e valida o output na porta série.
- **Qualidade:** zero warnings, `cargo clippy -- -D warnings` limpo, comentário `// SAFETY: <invariante>` acima de cada bloco `unsafe`.
