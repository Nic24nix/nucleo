# AGENTS.md — nucleo

Kernel monolítico modular em Rust no_std, x86_64 (x86_64-unknown-none), Limine Base Revision 3.
Âmbito: APENAS o kernel. Bootloader/imagem, init, libc, shell e userland ficam para uma fase posterior.
Repo: https://github.com/Nic24nix/nucleo (branch main). Trabalhar só em ~/nucleo no Ubuntu WSL, nunca em /mnt/c.

## Documentos de referência
docs/ARCHITECTURE.md, docs/boot-contract.md, docs/syscall-abi.md, docs/ROADMAP.md.
Não contradigas estes docs sem avisar o utilizador.

## Decisões aprovadas
- Limine Base Revision 3.
- Zero crates de terceiros no kernel, salvo aprovação explícita.
- PMM buddy desde o M2, ordens 0-11, excluir o primeiro MiB.
- ext2 read-only é opcional, só depois do M8.
- WSL para build e QEMU.

## Estado
- M1 CONCLUÍDO: build/link, clippy/fmt limpos, QEMU BIOS mostra "Hello kernel!",
  memory map/HHDM e int3 (#BP) recuperado sem triple fault.
- M2 CONCLUÍDO: memory map normalizado, buddy PMM integrado no boot com carve-out de
  metadados e selftest no QEMU (`check_m2.sh` termina ao ver PASS).
- M3 CONCLUÍDO: PML4 própria W^X/NX, PIC mascarado, LAPIC/IOAPIC, IDT com self-IPI e
  `PerCpu` via `GS_BASE`; relógio monotónico HPET/TSC (calibração ~10 ms com fallback PIT);
  tick LAPIC periódico de 10 ms (vetor `0x30`) sem scheduler nem preempção;
  `check_m3.sh` termina ao ver PASS (`make run-headless` corre M1→M2→M3).
- PRÓXIMO: M4 (scheduler + threads de kernel).

## Limitações conhecidas do M2
- `BuddyAllocator::alloc` faz scan linear pelas listas de blocos livres (não é O(log n)).
- `BuddyAllocator::free` é linear no tamanho do bloco percorrido/coalescência de bitmaps.
- O PMM ainda não faz reclaim de `BootloaderReclaimable`.

## Limitações conhecidas do M3
- O alias HHDM da região `ExecutableAndModules` é mapeado como `RW-NX` (como as restantes regiões HHDM). O mapeamento alto do kernel é W^X (`.text` RO-X, `.rodata` RO-NX, `.data/.bss` RW-NX), mas o alias HHDM físico da mesma memória continua gravável; enfraquece W^X via HHDM. Rever quando houver necessidade de escrever por HHDM (ou mudar para RO-NX).
- Os ramos de ativação de `EFER.NXE` e `CR0.WP` existem, mas não são exercitados no QEMU atual (`M3: EFER.NXE=already set CR0.WP=already set`).
- Frames de tabelas de paginação M3 e o frame de prova pós-`CR3` são intencionalmente leaked (nunca libertados; política no-free do M3).
- Com um HPET de contador de 32 bits e `period_fs=10_000_000` (10 ns/tick), o contador
  dá a volta em ~43 s (`2^32 * 10 ns ≈ 42,95 s`): `monotonic_ns()` tem de ser chamado
  pelo menos uma vez nesse intervalo para o acumulador não perder uma volta completa.
- O handler do tick periódico do LAPIC (vetor `0x30`, 10 ms) é mínimo de propósito: apenas
  incrementa um contador atómico, guarda `rdtsc` na última posição de um pequeno array atómico
  (`[first, last]`) e envia EOI. Não chama `monotonic_ns`, não faz log e não usa o buddy.
  Ainda não há scheduler nem preempção: o kernel espera com `hlt` e depois fica em `sti;hlt`.

## M2 — plano aprovado
1. Normalizar o memory map: regiões Usable arredondadas para dentro, as outras para fora.
2. Reclaim de BootloaderReclaimable só depois de mudar para PML4 e stack próprias
   e de copiar os dados necessários.
3. Paging W^X/NX, HHDM em runtime, PAT com WC, SMEP/SMAP se suportados.
4. Heap slab+buddy como #[global_allocator].
5. Testes no host numa crate separada, perfil dev.
6. Stress no QEMU com frames/Box/Vec, e uma escrita em .rodata que deve dar #PF limpo com dump/CR2.
7. check_m2.sh termina após PASS.

## Regras
- Um commit por sub-passo.
- Todo o unsafe leva um comentário // SAFETY:.
- Zero warnings; clippy e fmt limpos.
- O buddy exige base alinhada a `MAX_BLOCK_SIZE`; alinhar a base para baixo e marcar o
  excedente como reservado, nunca passar uma base desalinhada.
- Se tiveres dúvida sobre uma API, registo ou MSR, PERGUNTA. Não inventes.

## Fluxo de branches
- `main` é a branch estável; `development` é a branch de trabalho diário.
- Todo o trabalho novo é feito e commitado em `development`. Nunca commitar diretamente em `main`.
- Antes de cada commit continuam a valer: `cargo test -p nucleo-host-tests`, `make clippy`,
  `make fmt`, `make run-headless`.
- Commits no formato conventional (`feat/fix/test/docs/build(mN): ...`).
- O merge de `development` para `main` só acontece quando o utilizador pedir explicitamente,
  e deve ser feito com `git merge --no-ff`, para ficar um commit de merge por marco.
- Nunca fazer force push, nem em `main`, nem em `development`.
- Nunca fazer `git push` para `main` sem pedido explícito.

## Comandos
Corre sempre build, testes e git dentro do WSL, nunca no Windows:
wsl -d Ubuntu -e bash -lc "cd ~/nucleo && make clippy"
Edita ficheiros só pelo caminho \\wsl.localhost\Ubuntu\home\nicolas\nucleo.
Alvos: make clippy, make fmt, make run-headless.
