# Contrato de Arranque (Boot Contract)

> Protocolo fixado: **Limine Boot Protocol — Base Revision 3** (`LIMINE_BASE_REVISION(3)`).
> Qualquer bootloader externo compatível deve satisfazer este contrato antes de transferir o controlo para o símbolo de entrada `_start` do kernel.

## 1. Formato da imagem do kernel
- Ficheiro: **ELF64** executável (`ET_EXEC`), little-endian, `EM_X86_64` (futuramente `EM_AARCH64`).
- Endereço virtual de carregamento: metade superior (`>= 0xFFFF_FFFF_8000_0000`, linkado em `0xFFFF_FFFF_8000_0000`).
- Secção `.limine_requests`: delimitada por `LIMINE_REQUESTS_START_MARKER` e `LIMINE_REQUESTS_END_MARKER`, alinhamento de 8 bytes.
- Segmentos `PT_LOAD` com flags `PF_R`/`PF_W`/`PF_X` estritas (`W^X`): o bootloader **deve** respeitar as flags de cada segmento ao mapear o kernel.

## 2. Requests enviadas pelo kernel (nomes oficiais da spec Limine)

| Request (macro oficial) | `revision` | Obrigatória | Finalidade |
| --- | ---: | --- | --- |
| `LIMINE_BASE_REVISION(3)` | — | Sim | Fixa a revisão 3 da ABI Limine |
| `LIMINE_PAGING_MODE_REQUEST` | 0 | Sim | Pede paging de 4 níveis (`LIMINE_PAGING_MODE_X86_64_4LVL`) |
| `LIMINE_STACK_SIZE_REQUEST` | 0 | Opcional | Pede stack inicial de boot (ex.: 64 KiB) para o BSP |
| `LIMINE_HHDM_REQUEST` | 0 | Sim | Obtém o offset dinâmico do Higher-Half Direct Map |
| `LIMINE_MEMMAP_REQUEST` | 0 | Sim | Mapa de memória física |
| `LIMINE_EXECUTABLE_ADDRESS_REQUEST` | 0 | Sim | Endereço físico e virtual onde o executável foi carregado |
| `LIMINE_EXECUTABLE_CMDLINE_REQUEST` | 0 | Sim | Linha de comando do kernel (UTF-8, terminada em `\0`) |
| `LIMINE_MODULE_REQUEST` | 0 | M6+ | Localização do módulo `initramfs` (`cpio` `newc`) |
| `LIMINE_FRAMEBUFFER_REQUEST` | 0 | Recomendada | Framebuffer linear RGB (fallback: apenas porta série) |
| `LIMINE_RSDP_REQUEST` | 0 | M3+ | **Endereço físico** da ACPI RSDP (semântica Base Rev. 3) |
| `LIMINE_MP_REQUEST` | 0 | M9 | Arranque dos Application Processors (APs) |

*(Os nomes antigos `KERNEL_ADDRESS`, `KERNEL_CMDLINE`, `SMP` e `MEMORY_MAP` não são usados — seguimos estritamente os nomes `EXECUTABLE_ADDRESS`, `EXECUTABLE_CMDLINE`, `MP` e `MEMMAP` da spec atual.)*

### Marcadores e constantes Base Rev. 3
- `LIMINE_REQUESTS_START_MARKER`: `[0xf6b8f4b39de7d1ae, 0xfab91a6940fcb9cf, 0x785c6ed015d3e316, 0x181e920a7852b9d9]`
- `LIMINE_REQUESTS_END_MARKER`: `[0xadc0e0531bb10d03, 0x9572709f31764c62]`
- `LIMINE_BASE_REVISION(3)`: `[0xf9562b2d5c95a6c8, 0x6a7b384944536bdc, 3]` (o bootloader escreve `0` no índice `[2]` se suportada)
- `LIMINE_COMMON_MAGIC`: `[0xc7b1dd30df4c8b88, 0x0a82e883a194f07b]`

## 3. Estado da CPU, registos e stack à entrada de `_start` (`x86_64`)
- **Modo:** 64-bit Long Mode com paging de 4 níveis (conforme `LIMINE_PAGING_MODE_REQUEST`).
- **Interrupções:** desativadas (`RFLAGS.IF = 0`), NMI não mascarada.
- **Direção de strings:** indefinida (`_start` executa `cld`).
- **Segmentos:** `CS` = código 64-bit Ring 0; `DS`/`ES`/`SS`/`FS`/`GS` = seletores flat de dados Ring 0. O kernel substitui GDT/TSS/IDT imediatamente no M1.
- **Stack (`RSP`):** válida e mapeada (pelo menos 64 KiB, ou o valor de `LIMINE_STACK_SIZE_REQUEST`), **com um endereço de retorno `0` empurrado pelo bootloader** — logo **`RSP` está desalinhado face a 16 bytes (`RSP % 16 == 8`)**, simulando uma entrada de função System V ABI. O stub `_start` carrega imediatamente a sua própria stack alinhada a 16 bytes (`.bss`) antes de chamar código Rust.
- **Controlo:** `CR0.PE = 1`, `CR0.PG = 1`, `CR0.WP = 1`, `IA32_EFER.LME = 1`, `IA32_EFER.LMA = 1`.
- **FPU/SSE:** o kernel é compilado sem SSE/MMX/x87 em `x86_64-unknown-none`.
- **Offset da HHDM:** **nunca** é hardcoded; o kernel lê `hhdm_request.response.offset` em runtime.

## 4. Regras de mapeamento da HHDM e mapa de memória (Base Rev. 3)

**Diferença crucial da Base Revision 3:**
1. A **HHDM NÃO mapeia os primeiros 4 GiB incondicionalmente**. Mapeia **apenas** regiões dos seguintes 4 tipos:
   - `LIMINE_MEMMAP_USABLE` (0)
   - `LIMINE_MEMMAP_BOOTLOADER_RECLAIMABLE` (5)
   - `LIMINE_MEMMAP_EXECUTABLE_AND_MODULES` (6)
   - `LIMINE_MEMMAP_FRAMEBUFFER` (7)
2. O campo `address` de `LIMINE_RSDP_REQUEST` é devolvido como **endereço físico** (não endereço virtual da HHDM).
3. **Consequência obrigatória:** o kernel mapeia **explicitamente** as seguintes regiões antes de as aceder:
   - Tabelas ACPI (`LIMINE_MEMMAP_ACPI_RECLAIMABLE`, `LIMINE_MEMMAP_ACPI_NVS`, e a própria RSDP)
   - `LAPIC` MMIO
   - `IOAPIC` MMIO
   - `HPET` MMIO
   - BARs de dispositivos PCI

Tipos de entrada em `limine_memmap_entry`:

| Valor | Constante oficial | Mapeado na HHDM (Rev. 3)? | Tratamento pelo kernel |
| ---: | --- | :---: | --- |
| 0 | `LIMINE_MEMMAP_USABLE` | Sim | RAM livre; entregue ao buddy PMM |
| 1 | `LIMINE_MEMMAP_RESERVED` | Não | Nunca alocada |
| 2 | `LIMINE_MEMMAP_ACPI_RECLAIMABLE` | Não | Mapeada explicitamente para parse ACPI |
| 3 | `LIMINE_MEMMAP_ACPI_NVS` | Não | Mapeada se necessário; nunca alocada |
| 4 | `LIMINE_MEMMAP_BAD_MEMORY` | Não | Nunca alocada nem mapeada |
| 5 | `LIMINE_MEMMAP_BOOTLOADER_RECLAIMABLE` | Sim | Só reclamada **após** PML4/stack próprias e cópia de memmap, framebuffer info e módulos |
| 6 | `LIMINE_MEMMAP_EXECUTABLE_AND_MODULES` | Sim | Kernel e módulos (`initramfs`); protegida no PMM |
| 7 | `LIMINE_MEMMAP_FRAMEBUFFER` | Sim | Remapeada com **PAT Write-Combining (WC)** + `NX` |

## 5. Ponteiro para o `initramfs`
- Passado através de `LIMINE_MODULE_REQUEST`.
- O módulo deve ter `path` ou `string` contendo `initramfs` (ou ser o primeiro módulo fornecido, como fallback).
- Formato esperado: arquivo **cpio `newc`** (`070701`), sem compressão no M6.
- No M6, o kernel **extrai o `initramfs` para um `tmpfs` montado em `/`**, deixando a raiz gravável.

## 6. Linha de comando (command line)
- String UTF-8 terminada por `\0` no campo `cmdline` da response de `LIMINE_EXECUTABLE_CMDLINE_REQUEST`.
- Chaves previstas (separadas por espaços):
  - `console=serial|fb|both` (omissão: `both` se framebuffer existir, senão `serial`)
  - `loglevel=error|warn|info|debug|trace` (omissão: `info`)
  - `init=/caminho/para/binario` (omissão: `/bin/hello` ou `/init` de teste)
  - `nosmp` (força arranque apenas no BSP)

## 7. Equivalente para futuro port `aarch64`
- Entrada em **EL1** (conforme spec Limine ARM64), interrupções mascaradas (`DAIF`).
- Ponteiro para DTB ou ACPI RSDP via request correspondente.
- `arch/aarch64/boot.rs` converte tudo para a mesma struct `BootInfo` independente de arquitetura consumida por `kernel_main`.
