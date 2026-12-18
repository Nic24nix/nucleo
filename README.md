# nucleo

Kernel de um sistema operativo monolítico e modular ao estilo Linux, escrito em **Rust `no_std`** com o mínimo de assembly.

- **Arquitetura alvo:** `x86_64` (camada `arch/` desenhada para portar para `aarch64` no futuro).
- **Bootloader:** externo, contrato **Limine Base Revision 3**.
- **Âmbito:** apenas o kernel (sem bootloader, init, shell, libc ou userland).
- **Dependências:** zero crates externas no kernel (apenas `core` e `alloc`, salvo exceção justificada).

## Documentação
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — arquitetura e decisões de desenho.
- [docs/boot-contract.md](docs/boot-contract.md) — contrato de arranque Limine Base Rev. 3.
- [docs/syscall-abi.md](docs/syscall-abi.md) — ABI, `errno`, layouts Linux x86_64 e tabela de syscalls.
- [docs/ROADMAP.md](docs/ROADMAP.md) — roadmap por milestones (M1–M9).
