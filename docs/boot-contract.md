# Contrato de Arranque (Boot Contract)

> Protocolo primário: **Limine Boot Protocol** (Base Revision 3).
> Qualquer bootloader externo compatível deve satisfazer este contrato antes de transferir o controlo para o símbolo de entrada `_start` do kernel.

## 1. Formato da imagem do kernel
- Ficheiro: **ELF64** executável (`ET_EXEC`), little-endian, `EM_X86_64` (futuramente `EM_AARCH64`).
- Endereço virtual de carregamento: metade superior (`>= 0xFFFF_FFFF_8000_0000`).
- Secção `.requests`: contém os marcadores de início/fim e as structs de request do protocolo Limine, com alinhamento de 8 bytes.
- Secções com flags `PF_R`/`PF_W`/`PF_X` estritas (`W^X`): o bootloader **deve** respeitar as flags de cada segmento `PT_LOAD` ao mapear a imagem do kernel.

## 2. Requests enviadas pelo kernel
O kernel inclui as seguintes requests na secção `.requests`:

| Request | Obrigatória | Finalidade |
| --- | --- | --- |
| `BaseRevision(3)` | Sim | Fixa a revisão da ABI Limine |
| `Hhdm` | Sim | Obtém o offset do Higher-Half Direct Map |
| `MemoryMap` | Sim | Mapa de memória física |
| `KernelAddress` | Sim | Endereço físico e virtual onde o kernel foi carregado |
| `ExecutableFile` / `Cmdline` | Sim | Linha de comando do kernel (UTF-8, terminada em `\0`) |
| `Module` | Sim (M6+) | Localização do `initramfs` (cpio `newc`) |
| `Framebuffer` | Recomendada | Framebuffer linear RGB (fallback: apenas porta série) |
| `Rsdp` | Sim (M3+) | Ponteiro para ACPI RSDP (LAPIC, IOAPIC, HPET, MCFG) |
| `Mp` (ex-`SMP`) | Sim (M8) | Arranque dos Application Processors (APs) |

## 3. Estado da CPU e registos à entrada de `_start` (`x86_64`)
- **Modo:** 64-bit Long Mode com paging de 4 níveis (ou 5 níveis, se pedido — o kernel pede 4 níveis).
- **Interrupções:** desativadas (`RFLAGS.IF = 0`), NMI não mascarada.
- **Direção de strings:** indefinida (o kernel executa `cld` imediatamente).
- **Segmentos:** `CS` = código 64-bit Ring 0; `DS`/`ES`/`SS`/`FS`/`GS` = seletores flat de dados Ring 0. O kernel substitui GDT/TSS/IDT imediatamente no M1 e não depende dos valores herdados.
- **Stack (`RSP`):** válida, alinhada a 16 bytes, mapeada com pelo menos 64 KiB utilizáveis (o kernel migra para uma stack própria na inicialização).
- **Controlo:** `CR0.PE = 1`, `CR0.PG = 1`, `CR0.WP = 1`, `IA32_EFER.LME = 1`, `IA32_EFER.LMA = 1`.
- **FPU/SSE:** `CR0`/`CR4` não assumidos pelo kernel (o código do kernel é compilado sem SSE/MMX/x87 em `x86_64-unknown-none`).
- **Endereços das respostas:** todos os ponteiros retornados nas responses apontam para o HHDM (ou memória mapeada pelo bootloader) e permanecem válidos até o kernel substituir as tabelas de páginas e reclamar regiões `BOOTLOADER_RECLAIMABLE`.

## 4. Mapa de memória
Cada entrada do mapa de memória contém `(base, length, kind)`:

| Tipo | Significado para o kernel |
| --- | --- |
| `Usable` | RAM livre; entregue ao alocador físico (PMM) |
| `BootloaderReclaimable` | Usada pelo bootloader (estruturas de boot, responses); copiada pelo kernel em M1/M2 e devolvida ao PMM após criar as page tables finais |
| `KernelAndModules` | Ocupada pela imagem ELF do kernel e módulos (`initramfs`); protegida contra alocação |
| `Framebuffer` | Memória de vídeo; mapeada com WC/UC e `NX` |
| `AcpiReclaimable` | Tabelas ACPI; mantidas acessíveis até ao parse completo |
| `AcpiNvs` | Reservada pelo firmware ACPI; nunca alocada |
| `Reserved` / `BadMemory` | Nunca alocada nem mapeada como RAM |

O bootloader garante que os intervalos de `Usable` são não sobrepostos e que o kernel pode lê-los via HHDM.

## 5. Ponteiro para o `initramfs`
- Passado através da `ModuleResponse` do Limine.
- O módulo deve ter `cmdline` ou `path` contendo `initramfs` (ou ser o primeiro módulo fornecido, como fallback).
- Formato esperado: arquivo **cpio `newc`** (`070701`), sem compressão no M6 (suporte opcional a gzip/zstd futuro).
- O kernel valida o endereço e tamanho antes de ler e copia/mantém a região fora da pool livre do PMM.

## 6. Linha de comando (command line)
- String UTF-8 terminada por `\0` no campo `cmdline` da `ExecutableFileResponse` (ou `KernelFileResponse` conforme revisão).
- Formato: pares separados por espaços (`chave=valor` ou flags).
- Chaves reservadas/previstas:
  - `console=serial|fb|both` (omissão: `both` se framebuffer existir, senão `serial`)
  - `loglevel=error|warn|info|debug|trace` (omissão: `info`)
  - `init=/caminho/para/binario` (omissão: `/bin/hello` ou `/init` de teste)
  - `nosmp` (força arranque apenas no BSP)

## 7. Contrato equivalente para futuro port `aarch64`
- Entrada em **EL1** (com MMU e caches configuráveis segundo a spec Limine ARM64), interrupções mascaradas (`DAIF`).
- Ponteiro para DTB (Device Tree) ou ACPI RSDP via request correspondente.
- O parser em `arch/aarch64/boot.rs` converte tudo para a mesma struct `BootInfo` independente de arquitetura consumida por `kernel_main`.
