# ABI de Syscalls (`nucleo`)

> Estado: **Proposta estável v0.1** (sujeita a revisão na aprovação da arquitetura).
> Inspirada na ABI Linux x86_64 para facilitar a escrita futura de uma libc/init compatíveis.

## 1. Convenção de chamada (`x86_64`)

- Instrução: **`SYSCALL`** (retorno via **`SYSRETQ`**).
- Número da syscall: `RAX`.
- Argumentos (até 6): `RDI`, `RSI`, `RDX`, `R10`, `R8`, `R9`.
  *(Nota: `RCX` é sobrescrito com `RIP` de retorno e `R11` com `RFLAGS` pela instrução `SYSCALL`.)*
- Valor de retorno: `RAX` (`>= 0` em sucesso; `-ERRNO` em erro).
- Registos preservados pelo kernel: `RBX`, `RBP`, `R12`, `R13`, `R14`, `R15`, `RSP` (exceto `execve`/`rt_sigreturn`).
- Registos clobbered: `RCX`, `R11` (pela própria instrução `SYSCALL`).
- Ponteiros passados pelo userspace são validados pelo kernel (`uaccess`): devem estar integralmente em `[0x1000, USER_MAX)`, sem overflow, mapeados com `USER` e permissão `R`/`W` adequada.

## 2. Códigos de erro (`errno`)

| Código | Valor | Significado |
| --- | --- | --- |
| `EPERM` | 1 | Operação não permitida |
| `ENOENT` | 2 | Ficheiro ou diretório inexistente |
| `ESRCH` | 3 | Processo inexistente |
| `EINTR` | 4 | Syscall interrompida por sinal |
| `EIO` | 5 | Erro de E/S |
| `ENXIO` | 6 | Dispositivo ou endereço inexistente |
| `ENOEXEC` | 8 | Formato de executável inválido / não suportado |
| `EBADF` | 9 | File descriptor inválido |
| `ECHILD` | 10 | Sem processos filhos |
| `EAGAIN` | 11 | Recurso temporariamente indisponível |
| `ENOMEM` | 12 | Sem memória |
| `EACCES` | 13 | Permissão negada |
| `EFAULT` | 14 | Ponteiro de utilizador inválido |
| `EBUSY` | 16 | Dispositivo/recurso ocupado |
| `EEXIST` | 17 | Já existe |
| `ENODEV` | 19 | Dispositivo inexistente |
| `ENOTDIR` | 20 | Não é um diretório |
| `EISDIR` | 21 | É um diretório |
| `EINVAL` | 22 | Argumento inválido |
| `EMFILE` | 24 | Demasiados ficheiros abertos |
| `ENOTTY` | 25 | `ioctl` inválido |
| `ENOSPC` | 28 | Sem espaço |
| `ESPIPE` | 29 | Seek ilegal (ex.: pipe) |
| `EROFS` | 30 | Sistema de ficheiros só de leitura |
| `EPIPE` | 32 | Pipe sem leitores |
| `ENOSYS` | 38 | Syscall não implementada |
| `ENOTEMPTY` | 39 | Diretório não vazio |
| `ELOOP` | 40 | Demasiados symlinks |

## 3. Tabela de syscalls

*(Números alinhados com Linux x86_64 sempre que aplicável; syscalls ainda não implementadas retornam `-ENOSYS`.)*

### Ficheiros e VFS (M6+)
| Nº | Nome | Assinatura |
| ---: | --- | --- |
| 0 | `read` | `(fd, buf, count) -> isize` |
| 1 | `write` | `(fd, buf, count) -> isize` |
| 2 | `open` | `(path, flags, mode) -> isize` |
| 3 | `close` | `(fd) -> isize` |
| 4 | `stat` | `(path, statbuf) -> isize` |
| 5 | `fstat` | `(fd, statbuf) -> isize` |
| 8 | `lseek` | `(fd, offset, whence) -> isize` |
| 16 | `ioctl` | `(fd, request, arg) -> isize` |
| 22 | `pipe` | `(fds_ptr) -> isize` |
| 32 | `dup` | `(oldfd) -> isize` |
| 33 | `dup2` | `(oldfd, newfd) -> isize` |
| 79 | `getcwd` | `(buf, size) -> isize` |
| 80 | `chdir` | `(path) -> isize` |
| 83 | `mkdir` | `(path, mode) -> isize` |
| 84 | `rmdir` | `(path) -> isize` |
| 87 | `unlink` | `(path) -> isize` |
| 217 | `getdents64` | `(fd, dirp, count) -> isize` |

### Gestão de memória (M5+)
| Nº | Nome | Assinatura |
| ---: | --- | --- |
| 9 | `mmap` | `(addr, length, prot, flags, fd, offset) -> isize` |
| 10 | `mprotect` | `(addr, length, prot) -> isize` |
| 11 | `munmap` | `(addr, length) -> isize` |
| 12 | `brk` | `(addr) -> isize` |

### Processos, threads e escalonamento (M5+)
| Nº | Nome | Assinatura |
| ---: | --- | --- |
| 24 | `sched_yield` | `() -> isize` |
| 39 | `getpid` | `() -> isize` |
| 56 | `clone` | `(flags, child_stack, parent_tid, child_tid, tls) -> isize` |
| 57 | `fork` | `() -> isize` |
| 59 | `execve` | `(path, argv, envp) -> isize` |
| 60 | `exit` | `(status) -> !` |
| 61 | `wait4` | `(pid, wstatus, options, rusage) -> isize` |
| 110 | `getppid` | `() -> isize` |
| 186 | `gettid` | `() -> isize` |
| 231 | `exit_group` | `(status) -> !` |

### Sinais (M8)
| Nº | Nome | Assinatura |
| ---: | --- | --- |
| 13 | `rt_sigaction` | `(signum, act, oldact, sigsetsize) -> isize` |
| 14 | `rt_sigprocmask` | `(how, set, oldset, sigsetsize) -> isize` |
| 15 | `rt_sigreturn` | `() -> isize` |
| 62 | `kill` | `(pid, sig) -> isize` |

### Memória partilhada SysV-like (M8)
| Nº | Nome | Assinatura |
| ---: | --- | --- |
| 29 | `shmget` | `(key, size, shmflg) -> isize` |
| 30 | `shmat` | `(shmid, shmaddr, shmflg) -> isize` |
| 67 | `shmdt` | `(shmaddr) -> isize` |

### Tempo (M5+)
| Nº | Nome | Assinatura |
| ---: | --- | --- |
| 35 | `nanosleep` | `(req, rem) -> isize` |
| 228 | `clock_gettime` | `(clockid, tp) -> isize` |

> **Nota para o M5:** antes de o VFS existir (M6), `write(1, buf, len)` e `write(2, buf, len)` podem escrever provisoriamente no sink de consola precoce (`klog`/serial), sendo ligados a `/dev/console` no M6.
