# nucleo

Kernel de um sistema operativo monolítico e modular ao estilo Linux, escrito em **Rust `no_std`** com o mínimo de assembly.

- **Arquitetura alvo:** `x86_64` (camada `arch/` desenhada para portar para `aarch64` no futuro).
- **Âmbito:** apenas o kernel (sem bootloader, init, shell, libc ou userland).
- **Estado:** fase de arquitetura e especificação (aguarda aprovação para iniciar o M1).

## Documentação
- [docs/ARCHITECTURE.md](docs/ARCHITECTURE.md) — arquitetura e decisões de desenho.
- [docs/boot-contract.md](docs/boot-contract.md) — contrato de arranque para o bootloader externo.
- [docs/syscall-abi.md](docs/syscall-abi.md) — ABI e tabela de syscalls.
- [docs/ROADMAP.md](docs/ROADMAP.md) — roadmap por milestones (M1–M8).
