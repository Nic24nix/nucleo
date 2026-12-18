# ABI de Syscalls (`nucleo`)

> Estado: **Proposta v0.2** (alinhada com Linux x86_64 e com [ROADMAP.md](ROADMAP.md)).

## 1. Convenção de chamada (`x86_64`)

- Instrução: **`SYSCALL`** (retorno via **`SYSRETQ`**).
- Número da syscall: `RAX`.
- Argumentos (até 6): `RDI`, `RSI`, `RDX`, `R10`, `R8`, `R9`.
- Valor de retorno: `RAX` (`>= 0` em sucesso; erro estritamente no intervalo **`-4095..-1`**, ou seja `-errno`).
- **Registos preservados:** o kernel preserva **TODOS** os registos do utilizador **exceto `RAX`, `RCX` e `R11`** (`RCX` recebe `RIP` de retorno e `R11` recebe `RFLAGS` pela própria instrução `SYSCALL`; `execve` e `rt_sigreturn` substituem deliberadamente o contexto de execução).
- **Segurança:** ponteiros passados pelo userspace são validados por `uaccess` (`[0x1000, USER_MAX)`, sem overflow, páginas mapeadas com `USER` e permissão `R`/`W` adequada) e copiados para buffers do kernel antes de interpretar.

## 2. Códigos de erro (`errno`, retornados como `-errno` em `-4095..-1`)

| Código | Valor | Significado |
| --- | ---: | --- |
| `EPERM` | 1 | Operação não permitida |
| `ENOENT` | 2 | Ficheiro ou diretório inexistente |
| `ESRCH` | 3 | Processo inexistente |
| `EINTR` | 4 | Syscall interrompida por sinal |
| `EIO` | 5 | Erro de E/S |
| `ENXIO` | 6 | Dispositivo ou endereço inexistente |
| `E2BIG` | 7 | Lista de argumentos/ambiente demasiado longa |
| `ENOEXEC` | 8 | Formato de executável inválido / não suportado |
| `EBADF` | 9 | File descriptor inválido |
| `ECHILD` | 10 | Sem processos filhos |
| `EAGAIN` | 11 | Recurso temporariamente indisponível |
| `ENOMEM` | 12 | Sem memória |
| `EACCES` | 13 | Permissão negada |
| `EFAULT` | 14 | Ponteiro de utilizador inválido |
| `EBUSY` | 16 | Dispositivo/recurso ocupado |
| `EEXIST` | 17 | Já existe |
| `EXDEV` | 18 | Link/rename entre sistemas de ficheiros diferentes |
| `ENODEV` | 19 | Dispositivo inexistente |
| `ENOTDIR` | 20 | Não é um diretório |
| `EISDIR` | 21 | É um diretório |
| `EINVAL` | 22 | Argumento inválido |
| `ENFILE` | 23 | Limite global de ficheiros abertos atingido |
| `EMFILE` | 24 | Demasiados ficheiros abertos no processo |
| `ENOTTY` | 25 | `ioctl` inválido para o dispositivo |
| `ENOSPC` | 28 | Sem espaço |
| `ESPIPE` | 29 | Seek ilegal (ex.: pipe) |
| `EROFS` | 30 | Sistema de ficheiros só de leitura |
| `EPIPE` | 32 | Pipe sem leitores |
| `ERANGE` | 34 | Resultado fora do intervalo / buffer insuficiente |
| `ENAMETOOLONG` | 36 | Nome de ficheiro ou caminho demasiado longo |
| `ENOSYS` | 38 | Syscall não implementada |
| `ENOTEMPTY` | 39 | Diretório não vazio |
| `ELOOP` | 40 | Demasiados symlinks |
| `EOPNOTSUPP` | 95 | Operação não suportada |
| `ETIMEDOUT` | 110 | Tempo limite excedido |

## 3. Tabela de syscalls (números Linux x86_64)

Syscalls ainda não implementadas num dado milestone retornam `-ENOSYS`.

### Ficheiros, VFS e TTY
| Nº | Nome | Assinatura | Milestone |
| ---: | --- | --- | :---: |
| 0 | `read` | `(fd, buf, count) -> isize` | M6 |
| 1 | `write` | `(fd, buf, count) -> isize` | M5a (consola) / M6 (VFS) |
| 2 | `open` | `(path, flags, mode) -> isize` | M6 |
| 3 | `close` | `(fd) -> isize` | M6 |
| 4 | `stat` | `(path, statbuf) -> isize` | M6 |
| 5 | `fstat` | `(fd, statbuf) -> isize` | M6 |
| 6 | `lstat` | `(path, statbuf) -> isize` | M6 |
| 7 | `poll` | `(fds, nfds, timeout_ms) -> isize` | M7 |
| 8 | `lseek` | `(fd, offset, whence) -> isize` | M6 |
| 16 | `ioctl` | `(fd, request, arg) -> isize` | M6 / M7 (`termios`) |
| 19 | `readv` | `(fd, iov, iovcnt) -> isize` | M6 |
| 20 | `writev` | `(fd, iov, iovcnt) -> isize` | M6 |
| 21 | `access` | `(path, mode) -> isize` | M6 |
| 32 | `dup` | `(oldfd) -> isize` | M6 |
| 33 | `dup2` | `(oldfd, newfd) -> isize` | M6 |
| 72 | `fcntl` | `(fd, cmd, arg) -> isize` | M6 |
| 79 | `getcwd` | `(buf, size) -> isize` | M6 |
| 80 | `chdir` | `(path) -> isize` | M6 |
| 82 | `rename` | `(oldpath, newpath) -> isize` | M6 |
| 83 | `mkdir` | `(path, mode) -> isize` | M6 |
| 84 | `rmdir` | `(path) -> isize` | M6 |
| 87 | `unlink` | `(path) -> isize` | M6 |
| 89 | `readlink` | `(path, buf, bufsiz) -> isize` | M6 |
| 165 | `mount` | `(source, target, fstype, flags, data) -> isize` | M6 |
| 217 | `getdents64` | `(fd, dirp, count) -> isize` | M6 |
| 257 | `openat` | `(dirfd, path, flags, mode) -> isize` | M6 |
| 262 | `newfstatat` | `(dirfd, path, statbuf, flags) -> isize` | M6 |

### Gestão de memória
| Nº | Nome | Assinatura | Milestone |
| ---: | --- | --- | :---: |
| 9 | `mmap` | `(addr, length, prot, flags, fd, offset) -> isize` | M5b |
| 10 | `mprotect` | `(addr, length, prot) -> isize` | M5b |
| 11 | `munmap` | `(addr, length) -> isize` | M5b |
| 12 | `brk` | `(addr) -> isize` | M5b |

### Processos, threads, credenciais e sistema
| Nº | Nome | Assinatura | Milestone |
| ---: | --- | --- | :---: |
| 24 | `sched_yield` | `() -> isize` | M5a |
| 39 | `getpid` | `() -> isize` | M5a |
| 56 | `clone` | `(flags, child_stack, parent_tid, child_tid, tls) -> isize` | M5c |
| 57 | `fork` | `() -> isize` | M5c |
| 59 | `execve` | `(path, argv, envp) -> isize` | M5c |
| 60 | `exit` | `(status) -> !` | M5a |
| 61 | `wait4` | `(pid, wstatus, options, rusage) -> isize` | M5c |
| 63 | `uname` | `(buf) -> isize` | M6 |
| 102 | `getuid` | `() -> isize` | M6 |
| 104 | `getgid` | `() -> isize` | M6 |
| 107 | `geteuid` | `() -> isize` | M6 |
| 108 | `getegid` | `() -> isize` | M6 |
| 109 | `setpgid` | `(pid, pgid) -> isize` | M8 |
| 110 | `getppid` | `() -> isize` | M5a |
| 112 | `setsid` | `() -> isize` | M8 |
| 158 | `arch_prctl` | `(code, addr) -> isize` (`ARCH_SET_FS`/`ARCH_GET_FS`) | M5a |
| 169 | `reboot` | `(magic1, magic2, cmd, arg) -> isize` | M8 |
| 186 | `gettid` | `() -> isize` | M5a |
| 202 | `futex` | `(uaddr, op, val, timeout, uaddr2, val3) -> isize` | M5c |
| 218 | `set_tid_address` | `(tidptr) -> isize` | M5a |
| 231 | `exit_group` | `(status) -> !` | M5a |

### IPC e Sinais (M8 — single-CPU)
| Nº | Nome | Assinatura | Milestone |
| ---: | --- | --- | :---: |
| 13 | `rt_sigaction` | `(signum, act, oldact, sigsetsize) -> isize` | M8 |
| 14 | `rt_sigprocmask` | `(how, set, oldset, sigsetsize) -> isize` | M8 |
| 15 | `rt_sigreturn` | `() -> isize` | M8 |
| 22 | `pipe` | `(fds_ptr) -> isize` | M8 |
| 29 | `shmget` | `(key, size, shmflg) -> isize` | M8 |
| 30 | `shmat` | `(shmid, shmaddr, shmflg) -> isize` | M8 |
| 62 | `kill` | `(pid, sig) -> isize` | M8 |
| 67 | `shmdt` | `(shmaddr) -> isize` | M8 |
| 293 | `pipe2` | `(fds_ptr, flags) -> isize` | M8 |

### Tempo
| Nº | Nome | Assinatura | Milestone |
| ---: | --- | --- | :---: |
| 35 | `nanosleep` | `(req, rem) -> isize` | M5a |
| 228 | `clock_gettime` | `(clockid, tp) -> isize` | M5a |

---

## 4. Layouts de estruturas compatíveis com Linux `x86_64`

Todos os layouts usam `#[repr(C)]` e ordem de bytes little-endian.

### `struct stat` (144 bytes)
```c
struct stat {
    uint64_t st_dev;
    uint64_t st_ino;
    uint64_t st_nlink;
    uint32_t st_mode;
    uint32_t st_uid;
    uint32_t st_gid;
    uint32_t __pad0;
    uint64_t st_rdev;
    int64_t  st_size;
    int64_t  st_blksize;
    int64_t  st_blocks;
    struct timespec st_atim;
    struct timespec st_mtim;
    struct timespec st_ctim;
    int64_t  __unused[3];
};
```

### `struct linux_dirent64`
```c
struct linux_dirent64 {
    uint64_t d_ino;
    int64_t  d_off;
    uint16_t d_reclen;   /* tamanho total alinhado a 8 bytes */
    uint8_t  d_type;     /* DT_UNKNOWN=0, DT_DIR=4, DT_CHR=2, DT_BLK=6, DT_REG=8, DT_LNK=10 */
    char     d_name[];   /* string UTF-8 terminada em '\0' */
};
```

### `struct timespec` (16 bytes)
```c
struct timespec {
    int64_t tv_sec;
    int64_t tv_nsec;     /* 0..999_999_999 */
};
```

### `struct termios` (60 bytes — ABI Linux x86_64)
```c
#define NCCS 32
struct termios {
    uint32_t c_iflag;
    uint32_t c_oflag;
    uint32_t c_cflag;
    uint32_t c_lflag;
    uint8_t  c_line;
    uint8_t  c_cc[NCCS];
    uint32_t c_ispeed;
    uint32_t c_ospeed;
};
```

### `struct utsname` (390 bytes)
```c
struct utsname {
    char sysname[65];    /* "nucleo" */
    char nodename[65];
    char release[65];    /* ex.: "0.1.0" */
    char version[65];
    char machine[65];    /* "x86_64" */
    char domainname[65];
};
```

### `struct kernel_sigaction` (32 bytes — usado por `rt_sigaction`)
```c
struct kernel_sigaction {
    uint64_t sa_handler;  /* SIG_DFL=0, SIG_IGN=1, ou endereço de função user */
    uint64_t sa_flags;    /* SA_RESTORER=0x04000000, SA_SIGINFO=4, SA_RESTART=0x10000000 */
    uint64_t sa_restorer; /* trampoline que invoca rt_sigreturn */
    uint64_t sa_mask;     /* sigset_t (64 bits; sigsetsize = 8) */
};
```

### `Elf64_auxv_t` (16 bytes — colocado na stack inicial após `envp`)
```c
struct auxv_entry {
    uint64_t a_type;
    uint64_t a_val;
};
/* Tipos usados:
 * AT_NULL=0, AT_PHDR=3, AT_PHENT=4, AT_PHNUM=5, AT_PAGESZ=6,
 * AT_BASE=7, AT_ENTRY=9, AT_UID=11, AT_EUID=12, AT_GID=13, AT_EGID=14
 */
```
