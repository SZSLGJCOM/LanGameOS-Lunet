/*
 * liblunet-native-exec.so — Clean-room freestanding AArch64 ELF loader for Android W^X.
 *
 * Why: Android 10+ (targetSdkVersion >= 29) SELinux enforces `neverallow untrusted_app
 * app_data_file:file execute_no_trans`, preventing direct `execve()` of guest binaries or
 * `ld-linux-aarch64.so.1` residing in app private storage (`/data/user/0/.../files/...`).
 * Binaries shipped in the APK's `nativeLibraryDir` (`apk_data_file`) are permitted to be
 * `execve()`d.
 *
 * Usage:
 *   1. Direct ld.so mode (dynamic guest ELFs):
 *      execve("<nativeLibraryDir>/liblunet-native-exec.so",
 *             [helper, "<rootfs>/lib/ld-linux-aarch64.so.1", "--library-path", ..., target, ...],
 *             envp)
 *   2. Static ELF mode (AArch64 ET_EXEC or static-PIE ET_DYN without PT_INTERP):
 *      execve("<nativeLibraryDir>/liblunet-native-exec.so",
 *             [helper, "--static", "<host_elf_path>", orig_argv0, argv1, ...],
 *             envp)
 *
 * Behavior (zero ptrace, zero libc, zero rootfs glibc coupling):
 *   1. Opens the target AArch64 ELF (argv[1] in direct mode, argv[2] in --static mode) and maps
 *      its PT_LOAD segments (fixed min_vaddr with MAP_FIXED for ET_EXEC; kernel-chosen base for
 *      ET_DYN; file mmap first with automatic anonymous mmap + pread + mprotect + icache sync
 *      fallback for strictest W^X kernels).
 *   2. Updates the Linux auxiliary vector (AT_PHDR, AT_PHENT, AT_PHNUM, AT_ENTRY, AT_BASE=0,
 *      AT_EXECFN) in place so ld.so or the static ELF sees kernel-identical auxv state.
 *   3. Drops the wrapper argv slots in place on the 16-byte-aligned kernel stack (1 slot in
 *      direct mode, 3 slots in --static mode) and jumps to the target's e_entry.
 */
#include <elf.h>
#include <stdint.h>
#include <stddef.h>

#define SYS_close        57
#define SYS_openat       56
#define SYS_write        64
#define SYS_pread64      67
#define SYS_exit_group   94
#define SYS_rt_sigaction 134
#define SYS_rt_sigprocmask 135
#define SYS_rt_sigreturn 139
#define SYS_mmap         222
#define SYS_mprotect     226

#define SIGSYS           31
#define SIG_UNBLOCK      1
#define SA_SIGINFO       0x00000004UL
#define SA_RESTORER      0x04000000UL
#define SA_NODEFER       0x40000000UL
#define SA_RESTART       0x10000000UL
#define ENOSYS_VAL       38

#define UCTX_OFF_REGS0   184
#define SIGINFO_OFF_SYS  24

#define AT_FDCWD        (-100)
#define O_RDONLY        0
#define O_CLOEXEC       02000000

#define PROT_NONE       0
#define PROT_READ       1
#define PROT_WRITE      2
#define PROT_EXEC       4

#define MAP_PRIVATE     0x02
#define MAP_FIXED       0x10
#define MAP_ANONYMOUS   0x20

#define AUX_NULL        0
#define AUX_PHDR        3
#define AUX_PHENT       4
#define AUX_PHNUM       5
#define AUX_PAGESZ      6
#define AUX_BASE        7
#define AUX_ENTRY       9
#define AUX_EXECFN      31

#define MAX_PHDRS       64

static inline long sys_call6(long num, long a0, long a1, long a2, long a3, long a4, long a5)
{
	register long x8 __asm__("x8") = num;
	register long x0 __asm__("x0") = a0;
	register long x1 __asm__("x1") = a1;
	register long x2 __asm__("x2") = a2;
	register long x3 __asm__("x3") = a3;
	register long x4 __asm__("x4") = a4;
	register long x5 __asm__("x5") = a5;
	__asm__ volatile("svc #0"
			 : "+r"(x0)
			 : "r"(x8), "r"(x1), "r"(x2), "r"(x3), "r"(x4), "r"(x5)
			 : "memory", "cc");
	return x0;
}

static inline long sys_openat(int dirfd, const char *path, int flags, int mode)
{
	return sys_call6(SYS_openat, dirfd, (long)path, flags, mode, 0, 0);
}

static inline long sys_close(int fd)
{
	return sys_call6(SYS_close, fd, 0, 0, 0, 0, 0);
}

static inline long sys_write(int fd, const void *buf, size_t len)
{
	return sys_call6(SYS_write, fd, (long)buf, (long)len, 0, 0, 0);
}

static inline long sys_pread(int fd, void *buf, size_t len, uint64_t off)
{
	return sys_call6(SYS_pread64, fd, (long)buf, (long)len, (long)off, 0, 0);
}

static inline long sys_mmap(uintptr_t addr, size_t len, int prot, int flags, int fd, uint64_t off)
{
	return sys_call6(SYS_mmap, (long)addr, (long)len, prot, flags, fd, (long)off);
}

static inline long sys_mprotect(uintptr_t addr, size_t len, int prot)
{
	return sys_call6(SYS_mprotect, (long)addr, (long)len, prot, 0, 0, 0);
}

__attribute__((noreturn))
static void die_msg(const char *msg, size_t len, int code)
{
	(void)sys_write(2, msg, len);
	(void)sys_call6(SYS_exit_group, code, 0, 0, 0, 0, 0);
	__builtin_unreachable();
}

static int pread_exact(int fd, void *buf, size_t len, uint64_t off)
{
	uint8_t *dst = (uint8_t *)buf;
	size_t done = 0;
	while (done < len) {
		long n = sys_pread(fd, dst + done, len - done, off + done);
		if (n <= 0)
			return -1;
		done += (size_t)n;
	}
	return 0;
}

static void zero_mem(uint8_t *dst, size_t len)
{
	for (size_t i = 0; i < len; i++)
		dst[i] = 0;
}

static int streq(const char *a, const char *b)
{
	if (!a || !b)
		return 0;
	while (*a && *b) {
		if (*a != *b)
			return 0;
		a++;
		b++;
	}
	return *a == *b;
}

static void sync_icache(uintptr_t start, uintptr_t end)
{
	uint64_t ctr;
	__asm__ volatile("mrs %0, ctr_el0" : "=r"(ctr));
	uintptr_t dline = (uintptr_t)4 << ((ctr >> 16) & 0xf);
	uintptr_t iline = (uintptr_t)4 << (ctr & 0xf);
	for (uintptr_t p = start & ~(dline - 1); p < end; p += dline)
		__asm__ volatile("dc cvau, %0" : : "r"(p) : "memory");
	__asm__ volatile("dsb ish" : : : "memory");
	for (uintptr_t p = start & ~(iline - 1); p < end; p += iline)
		__asm__ volatile("ic ivau, %0" : : "r"(p) : "memory");
	__asm__ volatile("dsb ish\nisb" : : : "memory");
}

static inline uintptr_t page_down(uintptr_t v, uintptr_t pg)
{
	return v & ~(pg - 1);
}

static inline uintptr_t page_up(uintptr_t v, uintptr_t pg)
{
	return (v + pg - 1) & ~(pg - 1);
}

struct kernel_sigaction {
	void (*sa_sigaction_fn)(int, void *, void *);
	unsigned long sa_flags;
	void (*sa_restorer)(void);
	uint64_t sa_mask;
};

__attribute__((visibility("hidden")))
extern void lunet_rt_sigreturn_trampoline(void);
__asm__(
	".text\n"
	".hidden lunet_rt_sigreturn_trampoline\n"
	".global lunet_rt_sigreturn_trampoline\n"
	".type lunet_rt_sigreturn_trampoline, %function\n"
	"lunet_rt_sigreturn_trampoline:\n"
	"  mov x8, #139\n"
	"  svc #0\n"
	".size lunet_rt_sigreturn_trampoline, .-lunet_rt_sigreturn_trampoline\n"
);

/*
 * Early seccomp SIGSYS handler active during ld-linux-aarch64.so.1 bootstrap (before
 * liblunet-vfs.so's constructor runs). Android untrusted_app's seccomp filter sends SIGSYS
 * (SECCOMP_RET_TRAP) on blocked syscalls such as rseq(293), faccessat2(439), openat2(437),
 * clone3(435), and set*id(143..152). Returning -ENOSYS (or 0 for no-op set*id) lets glibc
 * ld.so fall back cleanly instead of terminating with signal 31.
 */
static void early_sigsys_handler(int sig, void *info, void *uctx)
{
	(void)sig;
	if (!uctx)
		return;
	int nr = info ? *(const int *)((const uint8_t *)info + SIGINFO_OFF_SYS) : -1;
	int64_t ret = -ENOSYS_VAL;
	/* AArch64 setregid(143)..setresgid(150), setfsuid(151), setfsgid(152), setgroups(159) */
	if ((nr >= 143 && nr <= 152) || nr == 159)
		ret = 0;
	*(uint64_t *)((uint8_t *)uctx + UCTX_OFF_REGS0) = (uint64_t)ret;
}

static void install_early_sigsys(void)
{
	struct kernel_sigaction ksa;
	ksa.sa_sigaction_fn = early_sigsys_handler;
	ksa.sa_flags = SA_SIGINFO | SA_RESTART | SA_RESTORER | SA_NODEFER;
	ksa.sa_restorer = lunet_rt_sigreturn_trampoline;
	ksa.sa_mask = 0;
	(void)sys_call6(SYS_rt_sigaction, SIGSYS, (long)&ksa, 0, 8, 0, 0);
	uint64_t unblock = 1ULL << (SIGSYS - 1);
	(void)sys_call6(SYS_rt_sigprocmask, SIG_UNBLOCK, (long)&unblock, 0, 8, 0, 0);
}

__attribute__((noreturn))
static void jump_to_ldso(uint64_t *orig_sp, uintptr_t entry)
{
	__asm__ volatile(
		"mov sp, %0\n"
		"mov x0, xzr\n"
		"br %1\n"
		:
		: "r"(orig_sp), "r"(entry)
		: "x0", "memory");
	__builtin_unreachable();
}

__attribute__((used, noreturn))
void lunet_native_exec_main(uint64_t *sp)
{
	uint64_t argc = sp[0];
	if (argc < 2) {
		const char m[] = "lunet-native-exec: missing target path\n";
		die_msg(m, sizeof(m) - 1, 126);
	}
	const char *arg1 = (const char *)(uintptr_t)sp[2];
	size_t drop_args = 1;
	const char *elf_path = arg1;
	if (streq(arg1, "--static")) {
		if (argc < 4) {
			const char m[] = "lunet-native-exec: --static requires <elf> <argv0>\n";
			die_msg(m, sizeof(m) - 1, 126);
		}
		drop_args = 3;
		elf_path = (const char *)(uintptr_t)sp[3];
	}
	if (!elf_path || elf_path[0] == '\0') {
		const char m[] = "lunet-native-exec: empty elf path\n";
		die_msg(m, sizeof(m) - 1, 126);
	}

	/* Locate envp and auxv on the kernel initial stack. */
	uint64_t *p = &sp[1 + argc + 1]; /* first envp slot (after argv's NULL) */
	while (*p != 0)
		p++;
	uint64_t *auxv = p + 1;

	uintptr_t page_size = 4096;
	uint64_t *a = auxv;
	while (a[0] != AUX_NULL) {
		if (a[0] == AUX_PAGESZ && a[1] >= 4096)
			page_size = (uintptr_t)a[1];
		a += 2;
	}
	uint64_t *auxv_end = a + 2; /* past terminating {AT_NULL, 0} */

	long fd_res = sys_openat(AT_FDCWD, elf_path, O_RDONLY | O_CLOEXEC, 0);
	if (fd_res < 0) {
		const char m[] = "lunet-native-exec: open elf failed\n";
		die_msg(m, sizeof(m) - 1, 126);
	}
	int fd = (int)fd_res;

	Elf64_Ehdr eh;
	if (pread_exact(fd, &eh, sizeof(eh), 0) != 0 ||
	    eh.e_ident[0] != 0x7f || eh.e_ident[1] != 'E' ||
	    eh.e_ident[2] != 'L'  || eh.e_ident[3] != 'F' ||
	    eh.e_ident[EI_CLASS] != ELFCLASS64 ||
	    eh.e_machine != EM_AARCH64 ||
	    (eh.e_type != ET_EXEC && eh.e_type != ET_DYN) ||
	    eh.e_phentsize != sizeof(Elf64_Phdr) ||
	    eh.e_phnum == 0 || eh.e_phnum > MAX_PHDRS) {
		(void)sys_close(fd);
		const char m[] = "lunet-native-exec: invalid aarch64 ELF\n";
		die_msg(m, sizeof(m) - 1, 126);
	}

	Elf64_Phdr phdrs[MAX_PHDRS];
	if (pread_exact(fd, phdrs, (size_t)eh.e_phnum * sizeof(Elf64_Phdr), eh.e_phoff) != 0) {
		(void)sys_close(fd);
		const char m[] = "lunet-native-exec: read phdrs failed\n";
		die_msg(m, sizeof(m) - 1, 126);
	}

	uintptr_t min_vaddr = ~(uintptr_t)0;
	uintptr_t max_vaddr = 0;
	uintptr_t phdr_vaddr = 0;
	int have_phdr_vaddr = 0;

	for (uint16_t i = 0; i < eh.e_phnum; i++) {
		if (phdrs[i].p_type == PT_PHDR) {
			phdr_vaddr = (uintptr_t)phdrs[i].p_vaddr;
			have_phdr_vaddr = 1;
		}
		if (phdrs[i].p_type != PT_LOAD)
			continue;
		uintptr_t s = page_down((uintptr_t)phdrs[i].p_vaddr, page_size);
		uintptr_t e = page_up((uintptr_t)(phdrs[i].p_vaddr + phdrs[i].p_memsz), page_size);
		if (s < min_vaddr)
			min_vaddr = s;
		if (e > max_vaddr)
			max_vaddr = e;
		if (!have_phdr_vaddr &&
		    eh.e_phoff >= phdrs[i].p_offset &&
		    eh.e_phoff < phdrs[i].p_offset + phdrs[i].p_filesz) {
			phdr_vaddr = (uintptr_t)(phdrs[i].p_vaddr + (eh.e_phoff - phdrs[i].p_offset));
			have_phdr_vaddr = 1;
		}
	}
	if (min_vaddr >= max_vaddr) {
		(void)sys_close(fd);
		const char m[] = "lunet-native-exec: no PT_LOAD segments\n";
		die_msg(m, sizeof(m) - 1, 126);
	}

	size_t total_span = (size_t)(max_vaddr - min_vaddr);
	uintptr_t load_bias = 0;
	if (eh.e_type == ET_EXEC) {
		long base_res = sys_mmap(min_vaddr, total_span, PROT_NONE,
					 MAP_PRIVATE | MAP_ANONYMOUS | MAP_FIXED, -1, 0);
		if (base_res < 0 && base_res >= -4095) {
			(void)sys_close(fd);
			const char m[] = "lunet-native-exec: reserve fixed VA failed\n";
			die_msg(m, sizeof(m) - 1, 126);
		}
		load_bias = 0;
	} else {
		long base_res = sys_mmap(0, total_span, PROT_NONE,
					 MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
		if (base_res < 0 && base_res >= -4095) {
			(void)sys_close(fd);
			const char m[] = "lunet-native-exec: reserve VA failed\n";
			die_msg(m, sizeof(m) - 1, 126);
		}
		load_bias = (uintptr_t)base_res - min_vaddr;
	}

	for (uint16_t i = 0; i < eh.e_phnum; i++) {
		if (phdrs[i].p_type != PT_LOAD)
			continue;
		uintptr_t v_start = page_down((uintptr_t)phdrs[i].p_vaddr, page_size);
		uintptr_t f_off   = page_down((uintptr_t)phdrs[i].p_offset, page_size);
		uintptr_t f_end   = phdrs[i].p_filesz > 0
			? page_up((uintptr_t)(phdrs[i].p_vaddr + phdrs[i].p_filesz), page_size)
			: v_start;
		uintptr_t m_end   = page_up((uintptr_t)(phdrs[i].p_vaddr + phdrs[i].p_memsz), page_size);
		int prot = 0;
		if (phdrs[i].p_flags & PF_R) prot |= PROT_READ;
		if (phdrs[i].p_flags & PF_W) prot |= PROT_WRITE;
		if (phdrs[i].p_flags & PF_X) prot |= PROT_EXEC;

		if (f_end > v_start) {
			size_t map_len = (size_t)(f_end - v_start);
			long mr = sys_mmap(load_bias + v_start, map_len, prot,
					   MAP_PRIVATE | MAP_FIXED, fd, f_off);
			if (mr < 0 && mr >= -4095) {
				/* Strict W^X fallback: anonymous RW map + pread + mprotect + icache sync. */
				long ar = sys_mmap(load_bias + v_start, map_len,
						   PROT_READ | PROT_WRITE,
						   MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS, -1, 0);
				if (ar < 0 && ar >= -4095) {
					(void)sys_close(fd);
					const char m[] = "lunet-native-exec: anon mmap failed\n";
					die_msg(m, sizeof(m) - 1, 126);
				}
				if (phdrs[i].p_filesz > 0 &&
				    pread_exact(fd, (void *)(load_bias + (uintptr_t)phdrs[i].p_vaddr),
						(size_t)phdrs[i].p_filesz, phdrs[i].p_offset) != 0) {
					(void)sys_close(fd);
					const char m[] = "lunet-native-exec: pread segment failed\n";
					die_msg(m, sizeof(m) - 1, 126);
				}
				if (prot != (PROT_READ | PROT_WRITE)) {
					long mp = sys_mprotect(load_bias + v_start, map_len, prot);
					if (mp < 0) {
						(void)sys_close(fd);
						const char m[] = "lunet-native-exec: mprotect failed\n";
						die_msg(m, sizeof(m) - 1, 126);
					}
				}
				if (prot & PROT_EXEC)
					sync_icache(load_bias + v_start, load_bias + v_start + map_len);
			} else if (phdrs[i].p_flags & PF_W) {
				/* Zero the entire remaining tail of the last file-backed page (matches
				 * Linux kernel padzero(): glibc ld.so's minimal-malloc assumes bytes
				 * from p_vaddr+p_filesz to page_up(p_vaddr+p_filesz) are zeroed). */
				uintptr_t bss_start = (uintptr_t)(phdrs[i].p_vaddr + phdrs[i].p_filesz);
				if (f_end > bss_start)
					zero_mem((uint8_t *)(load_bias + bss_start),
						 (size_t)(f_end - bss_start));
			}
		}

		if (m_end > f_end) {
			long br = sys_mmap(load_bias + f_end, (size_t)(m_end - f_end), prot,
					   MAP_PRIVATE | MAP_FIXED | MAP_ANONYMOUS, -1, 0);
			if (br < 0 && br >= -4095) {
				(void)sys_close(fd);
				const char m[] = "lunet-native-exec: bss mmap failed\n";
				die_msg(m, sizeof(m) - 1, 126);
			}
		}
	}

	(void)sys_close(fd);

	uintptr_t entry = load_bias + (uintptr_t)eh.e_entry;

	/* Patch auxv in place (matches kernel execve() of ld.so or static ELF). */
	for (uint64_t *q = auxv; q[0] != AUX_NULL; q += 2) {
		switch (q[0]) {
		case AUX_PHDR:
			q[1] = have_phdr_vaddr ? (uint64_t)(load_bias + phdr_vaddr) : 0;
			break;
		case AUX_PHENT:
			q[1] = (uint64_t)eh.e_phentsize;
			break;
		case AUX_PHNUM:
			q[1] = (uint64_t)eh.e_phnum;
			break;
		case AUX_ENTRY:
			q[1] = (uint64_t)entry;
			break;
		case AUX_BASE:
			q[1] = 0;
			break;
		case AUX_EXECFN:
			q[1] = (uint64_t)(uintptr_t)elf_path;
			break;
		default:
			break;
		}
	}

	/* Install early SIGSYS handler before entering target so Android untrusted_app
	 * seccomp traps during bootstrap return -ENOSYS cleanly. */
	install_early_sigsys();

	/* Drop wrapper argv slots in place so sp stays 16-byte aligned:
	 *   - direct ld.so mode (drop_args=1): target sees [ldso_path, ...]
	 *   - --static mode     (drop_args=3): target sees [orig_argv0, argv1, ...] */
	sp[0] = argc - drop_args;
	size_t shift_words = (size_t)(auxv_end - &sp[1 + drop_args]);
	for (size_t w = 0; w < shift_words; w++)
		sp[1 + w] = sp[1 + drop_args + w];
	for (size_t w = 0; w < drop_args; w++)
		sp[1 + shift_words + w] = 0;

	jump_to_ldso(sp, entry);
}

__asm__(
	".text\n"
	".global _start\n"
	".type _start, %function\n"
	"_start:\n"
	"  mov x0, sp\n"
	"  b lunet_native_exec_main\n"
	".size _start, .-_start\n"
);
