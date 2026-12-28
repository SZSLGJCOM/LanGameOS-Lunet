# Reproducible NDK build of PRoot (termux/proot) with talloc statically linked, for Lunet arm64-v8a.
#
# PRoot is GPL-2.0 and talloc is LGPL-3.0+. Lunet runs the result only as a separate process
# (libproot.so exec'd from nativeLibraryDir, see crates/lunet-guest-launcher); nothing here is
# linked into Lunet's own code. The pinned source archives are copied to <WorkRoot>\a\out\sources so
# the exact corresponding source can be published next to the APK.
#
#   powershell -NoProfile -File build-proot.ps1 -WorkRoot <empty directory> -NdkRoot <NDK 30.0.16248370>
#
# Output (<WorkRoot>\a\out): libproot.so, libproot-loader.so, proot-build-manifest.json, sources\*.
# The same pins, NDK and script produce byte-identical outputs; -Verify rebuilds in a second
# directory and fails if any output differs.
param(
    [Parameter(Mandatory)] [string] $WorkRoot,
    [Parameter(Mandatory)] [string] $NdkRoot,
    [switch] $Verify
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$NdkRevision = '30.0.16248370'
$Api = 29
$ProotVersion = '5.1.107.101'
$TallocVersion = '2.5.0'
# Default loader path compiled into PRoot. Lunet always sets PROOT_LOADER to
# nativeLibraryDir/libproot-loader.so, which takes precedence (src/execve/enter.c).
$UnbundledLoaderDir = '/data/data/com.langame.lunet/files/proot'
$Pins = [ordered]@{
    "proot-$ProotVersion.zip"      = @("https://github.com/termux/proot/archive/v$ProotVersion.zip", 'a66743f50c7b0bac1913b83bf55e139d679c80a0ca2808eec76432a65640017f', 'GPL-2.0-or-later')
    "talloc-$TallocVersion.tar.gz" = @("https://www.samba.org/ftp/talloc/talloc-$TallocVersion.tar.gz", '912afa237510ae542a7733998eb18a12bcda35ab6729c8e2ddb43e8d0ebab007', 'LGPL-3.0-or-later')
}
# Object list of src/GNUmakefile at the pinned tag (loader built separately, unbundled).
$ProotObjects = @(
    'cli/cli', 'cli/proot', 'cli/note',
    'execve/enter', 'execve/exit', 'execve/shebang', 'execve/elf', 'execve/ldso', 'execve/auxv', 'execve/aoxp',
    'path/binding', 'path/glue', 'path/canon', 'path/f2fs-bug', 'path/path', 'path/proc', 'path/temp',
    'syscall/seccomp', 'syscall/syscall', 'syscall/chain', 'syscall/enter', 'syscall/exit', 'syscall/sysnum',
    'syscall/socket', 'syscall/heap', 'syscall/rlimit', 'syscall/pipe_shadow',
    'tracee/tracee', 'tracee/mem', 'tracee/reg', 'tracee/event', 'tracee/seccomp', 'tracee/statx',
    'ptrace/ptrace', 'ptrace/user', 'ptrace/wait',
    'extension/extension', 'extension/ashmem_memfd/ashmem_memfd', 'extension/kompat/kompat',
    'extension/fake_id0/chown', 'extension/fake_id0/chroot', 'extension/fake_id0/getsockopt',
    'extension/fake_id0/sendmsg', 'extension/fake_id0/socket', 'extension/fake_id0/open',
    'extension/fake_id0/unlink', 'extension/fake_id0/rename', 'extension/fake_id0/chmod',
    'extension/fake_id0/utimensat', 'extension/fake_id0/access', 'extension/fake_id0/exec',
    'extension/fake_id0/link', 'extension/fake_id0/symlink', 'extension/fake_id0/mk', 'extension/fake_id0/stat',
    'extension/fake_id0/helper_functions', 'extension/fake_id0/fake_id0',
    'extension/hidden_files/hidden_files', 'extension/mountinfo/mountinfo', 'extension/port_switch/port_switch',
    'extension/sysvipc/sysvipc', 'extension/sysvipc/sysvipc_msg', 'extension/sysvipc/sysvipc_sem',
    'extension/sysvipc/sysvipc_shm', 'extension/link2symlink/link2symlink',
    'extension/fix_symlink_size/fix_symlink_size'
)

function Invoke-Tool([string] $Exe, [string[]] $Arguments) {
    & $Exe @Arguments
    if ($LASTEXITCODE) { throw "$([IO.Path]::GetFileName($Exe)) failed ($LASTEXITCODE): $($Arguments -join ' ')" }
}

function Build-Once([string] $Root) {
    if (Test-Path -LiteralPath $Root) { throw "$Root exists; use a fresh -WorkRoot" }
    $props = Join-Path $NdkRoot 'source.properties'
    if (-not (Test-Path -LiteralPath $props)) { throw "NDK not found: $NdkRoot" }
    if ((Get-Content -LiteralPath $props) -notcontains "Pkg.Revision = $NdkRevision") { throw "NDK must be $NdkRevision" }
    $tc = Join-Path $NdkRoot 'toolchains\llvm\prebuilt\windows-x86_64\bin'
    $clang = Join-Path $tc 'clang.exe'
    $ar = Join-Path $tc 'llvm-ar.exe'
    $strip = Join-Path $tc 'llvm-strip.exe'
    $readelf = Join-Path $tc 'llvm-readelf.exe'

    $dl = Join-Path $Root 'dl'
    $src = Join-Path $Root 'src'
    $obj = Join-Path $Root 'obj'
    $out = Join-Path $Root 'out'
    foreach ($d in @($dl, $src, $obj, $out, (Join-Path $out 'sources'))) { [void][IO.Directory]::CreateDirectory($d) }
    $cache = Join-Path $WorkRoot 'download-cache'
    [void][IO.Directory]::CreateDirectory($cache)
    foreach ($name in $Pins.Keys) {
        # A source bundle carries the pinned archives beside this script.
        $cached = Join-Path $PSScriptRoot $name
        if (-not (Test-Path -LiteralPath $cached -PathType Leaf)) {
            $cached = Join-Path $cache $name
            if (-not (Test-Path -LiteralPath $cached)) {
                Invoke-WebRequest -UseBasicParsing -Uri $Pins[$name][0] -OutFile $cached
            }
        }
        $sha = (Get-FileHash -LiteralPath $cached -Algorithm SHA256).Hash.ToLowerInvariant()
        if ($sha -cne $Pins[$name][1]) { throw "$name sha256 $sha does not match pin $($Pins[$name][1])" }
        Copy-Item -LiteralPath $cached -Destination (Join-Path $dl $name)
        Copy-Item -LiteralPath $cached -Destination (Join-Path $out "sources\$name")
        # bsdtar cannot recreate the archive's symlinks on Windows; Expand-Archive keeps them as files.
        if ($name.EndsWith('.zip')) { Expand-Archive -LiteralPath (Join-Path $dl $name) -DestinationPath $src }
        else { Invoke-Tool 'tar.exe' @('-xf', (Join-Path $dl $name), '-C', $src) }
    }
    $ps = Join-Path $src "proot-$ProotVersion\src"
    $ts = Join-Path $src "talloc-$TallocVersion"
    $shim = Join-Path $PSScriptRoot 'talloc-shim'
    if (-not (Test-Path -LiteralPath (Join-Path $shim 'replace.h'))) { throw "talloc shim missing: $shim" }
    # Lunet patch to the pinned PRoot source (this script plus the archive is the corresponding source):
    # execveat() with an absolute pathname and no flags is an execve, because the kernel ignores dirfd
    # then. FEX re-executes /proc/self/exe that way with dirfd = the x86 ELF it opened (Wine's loader
    # and wineserver under FEX); PRoot 5.1.107.101 refuses any dirfd but AT_FDCWD (ENOSYS).
    $enterC = Join-Path $ps 'syscall\enter.c'
    $enterSrc = [IO.File]::ReadAllText($enterC)
    $execveatOld = "`tcase PR_execveat:`n`t`tif ((int) peek_reg(tracee, CURRENT, SYSARG_1) == AT_FDCWD) {`n"
    $execveatNew = "`tcase PR_execveat:`n`t`tif ((int) peek_reg(tracee, CURRENT, SYSARG_1) == AT_FDCWD`n" +
        "`t`t    || ((int) peek_reg(tracee, CURRENT, SYSARG_5) == 0 && lunet_absolute_path_arg(tracee, SYSARG_2))) {`n"
    $helperAnchor = "int translate_syscall_enter(Tracee *tracee)`n"
    $helper = "/* Lunet: whether the path argument in register REG starts with '/'. */`n" +
        "static bool lunet_absolute_path_arg(const Tracee *tracee, Reg reg)`n{`n`tchar first = 0;`n`n" +
        "`treturn read_data(tracee, &first, peek_reg(tracee, CURRENT, reg), 1) == 0 && first == '/';`n}`n`n"
    foreach ($a in @($execveatOld, $helperAnchor)) {
        if ($enterSrc.Split(@($a), [StringSplitOptions]::None).Count -ne 2) { throw 'PRoot execveat patch: anchor not found exactly once' }
    }
    $enterSrc = $enterSrc.Replace($helperAnchor, $helper + $helperAnchor).Replace($execveatOld, $execveatNew)
    [IO.File]::WriteAllText($enterC, $enterSrc, [Text.UTF8Encoding]::new($false))

    # Lunet patch 2: Android 5.10 GKI kernels with CONFIG_SPECULATIVE_PAGE_FAULT=y misreport
    # multithreaded permission faults (PROT_NONE / PROT_READ) with si_code == SEGV_MAPERR instead
    # of SEGV_ACCERR. FEX's deferred-signal handler requires SEGV_ACCERR to unprotect Thread+0x2000;
    # SEGV_MAPERR causes infinite recursive SIGSEGV stack overflow (exit 139). Repair si_code to
    # SEGV_ACCERR when the faulting address belongs to an existing VMA (fast-path process_vm_readv
    # for readable pages, fallback /proc/<tid>/maps scan for PROT_NONE).
    $eventC = Join-Path $ps 'tracee\event.c'
    $eventSrc = [IO.File]::ReadAllText($eventC)
    $eventIncAnchor = "#include <inttypes.h>   /* PRI*, */`n"
    $eventIncNew = $eventIncAnchor +
        "#include <fcntl.h>      /* open(2), O_RDONLY, O_CLOEXEC, */`n" +
        "#include <stdint.h>     /* uintptr_t, */`n" +
        "#include <stdio.h>      /* snprintf(3), */`n" +
        "#include <sys/uio.h>    /* process_vm_readv(2), struct iovec, */`n"
    $eventHelperAnchor = "static bool kernel_supports_ptrace_event_seccomp(void)`n"
    $eventHelper = @"
/* Lunet: check whether ADDR falls inside a mapped VMA of TID via /proc/<tid>/maps. */
static bool lunet_vma_contains(pid_t tid, uintptr_t addr)
{
	char path[64];
	char buf[8192];
	int fd;
	enum { PARSE_START = 0, PARSE_END = 1, SKIP_LINE = 2 } state = PARSE_START;
	uintptr_t start = 0;
	uintptr_t end = 0;

	snprintf(path, sizeof(path), "/proc/%d/maps", (int) tid);
	fd = open(path, O_RDONLY | O_CLOEXEC);
	if (fd < 0)
		return false;

	for (;;) {
		ssize_t n = read(fd, buf, sizeof(buf));
		if (n < 0) {
			if (errno == EINTR)
				continue;
			break;
		}
		if (n == 0)
			break;

		const char *p = buf;
		const char *limit = buf + n;
		while (p < limit) {
			if (state == SKIP_LINE) {
				const char *nl = memchr(p, '\n', (size_t) (limit - p));
				if (nl == NULL)
					break;
				p = nl + 1;
				start = 0;
				end = 0;
				state = PARSE_START;
				continue;
			}
			unsigned char c = (unsigned char) *p++;
			unsigned int digit;
			if (c >= '0' && c <= '9')
				digit = (unsigned int) (c - '0');
			else if (c >= 'a' && c <= 'f')
				digit = (unsigned int) (c - 'a' + 10);
			else if (c >= 'A' && c <= 'F')
				digit = (unsigned int) (c - 'A' + 10);
			else if (state == PARSE_START && c == '-') {
				state = PARSE_END;
				continue;
			}
			else if (state == PARSE_END && c == ' ') {
				if (addr < start) {
					close(fd);
					return false;
				}
				if (addr < end) {
					close(fd);
					return true;
				}
				state = SKIP_LINE;
				continue;
			}
			else {
				if (c == '\n') {
					start = 0;
					end = 0;
					state = PARSE_START;
				}
				else {
					state = SKIP_LINE;
				}
				continue;
			}
			if (state == PARSE_START)
				start = (start << 4) | digit;
			else
				end = (end << 4) | digit;
		}
	}
	close(fd);
	return false;
}

/* Lunet: repair Android 5.10 SPF SIGSEGV si_code SEGV_MAPERR -> SEGV_ACCERR on mapped VMAs. */
static void lunet_fixup_spf_sigsegv(const Tracee *tracee)
{
	siginfo_t siginfo;
	uintptr_t addr;
	bool mapped = false;

	memset(&siginfo, 0, sizeof(siginfo));
	if (ptrace(PTRACE_GETSIGINFO, tracee->pid, NULL, &siginfo) < 0)
		return;
	if (siginfo.si_signo != SIGSEGV || siginfo.si_code != SEGV_MAPERR)
		return;

	addr = (uintptr_t) siginfo.si_addr;
	if (addr < 0x1000)
		return;

	{
		unsigned char byte = 0;
		struct iovec local = { .iov_base = &byte, .iov_len = 1 };
		struct iovec remote = { .iov_base = (void *) addr, .iov_len = 1 };
		if (process_vm_readv(tracee->pid, &local, 1, &remote, 1, 0) == 1)
			mapped = true;
	}

	if (!mapped)
		mapped = lunet_vma_contains(tracee->pid, addr);

	if (!mapped)
		return;

	siginfo.si_code = SEGV_ACCERR;
	(void) ptrace(PTRACE_SETSIGINFO, tracee->pid, NULL, &siginfo);
}

"@
    $eventHelper = $eventHelper.Replace("`r`n", "`n")
    $eventDefaultOld = "`t`tdefault:`n" +
        "`t`t`t/* Deliver this signal as-is,`n" +
        "`t`t`t * unless we're chaining syscall.  */`n" +
        "`t`t`tif (tracee->chain.syscalls != NULL || tracee->restore_original_regs_after_seccomp_event) {`n" +
        "`t`t`t`tVERBOSE(tracee, 5,`n" +
        "`t`t`t`t`t`t`"vpid %`" PRIu64 `": suppressing signal during chain signal=%d, prev suppressed_signal=%d`",`n" +
        "`t`t`t`t`t`ttracee->vpid, signal, tracee->chain.suppressed_signal);`n" +
        "`t`t`t`ttracee->chain.suppressed_signal = signal;`n" +
        "`t`t`t`tsignal = 0;`n" +
        "`t`t`t}`n" +
        "`t`t`tbreak;`n"
    $eventDefaultNew = "`t`tdefault:`n" +
        "`t`t`t/* Deliver this signal as-is,`n" +
        "`t`t`t * unless we're chaining syscall.  */`n" +
        "`t`t`tif (tracee->chain.syscalls != NULL || tracee->restore_original_regs_after_seccomp_event) {`n" +
        "`t`t`t`tVERBOSE(tracee, 5,`n" +
        "`t`t`t`t`t`t`"vpid %`" PRIu64 `": suppressing signal during chain signal=%d, prev suppressed_signal=%d`",`n" +
        "`t`t`t`t`t`ttracee->vpid, signal, tracee->chain.suppressed_signal);`n" +
        "`t`t`t`ttracee->chain.suppressed_signal = signal;`n" +
        "`t`t`t`tsignal = 0;`n" +
        "`t`t`t}`n" +
        "`t`t`telse if (signal == SIGSEGV) {`n" +
        "`t`t`t`tlunet_fixup_spf_sigsegv(tracee);`n" +
        "`t`t`t}`n" +
        "`t`t`tbreak;`n"
    foreach ($a in @($eventIncAnchor, $eventHelperAnchor, $eventDefaultOld)) {
        if ($eventSrc.Split(@($a), [StringSplitOptions]::None).Count -ne 2) { throw 'PRoot sigsegv-spf-accerr patch: anchor not found exactly once' }
    }
    $eventSrc = $eventSrc.Replace($eventIncAnchor, $eventIncNew).Replace($eventHelperAnchor, $eventHelper + $eventHelperAnchor).Replace($eventDefaultOld, $eventDefaultNew)
    [IO.File]::WriteAllText($eventC, $eventSrc, [Text.UTF8Encoding]::new($false))

    # Lunet patch 4: opt-in fast IPC & fstat bypass (enabled when PROOT_LUNET_FAST_IPC=1).
    # Wayland, X11, Chromium Mojo IPC, Wine wineserver, host-export DMA-BUF and audio/evdev
    # execute tens of thousands of sendmsg/recvmsg/sendto(NULL)/fstat syscalls per second.
    # Upstream termux/proot traps:
    # - PR_socket / PR_recvmsg / PR_recvfrom solely for AF_NETLINK bubblewrap emulation;
    #   Lunet never runs bubblewrap and Android SELinux permits nlmsg_read on real netlink.
    # - PR_sendmsg / PR_sendmmsg solely for unconnected AF_UNIX msg_name translation;
    #   connected sockets (PR_bind / PR_connect remain traced) pass msg_name == NULL.
    # - PR_sendto even when dest_addr (args[4]) == NULL; we keep non-NULL dest_addr traced
    #   in cBPF so unconnected datagram sends still translate AF_UNIX paths.
    # - PR_fstat / PR_fstat64 in link2symlink with FILTER_SYSEXIT (2 ptrace stops + /proc/pid/fd
    #   readlink + lstat per fstat) solely to fake st_nlink on .l2s.* pseudo-hardlinks.
    # Leaving PROOT_LUNET_FAST_IPC unset or != "1" preserves upstream behavior identically.
    $enterFastIncOld = "#include <linux/netlink.h>"
    $enterFastIncNew = "#include <stdlib.h>      /* getenv(3), */`n" + $enterFastIncOld
    $enterFastSocketOld = "`tcase PR_socket: {`n" +
        "`t`tword_t domain = peek_reg(tracee, CURRENT, SYSARG_1);`n" +
        "`t`tword_t protocol = peek_reg(tracee, CURRENT, SYSARG_3);`n" +
        "`t`tif (domain == AF_NETLINK && protocol == NETLINK_ROUTE) {"
    $enterFastSocketNew = "`tcase PR_socket: {`n" +
        "`t`tword_t domain = peek_reg(tracee, CURRENT, SYSARG_1);`n" +
        "`t`tword_t protocol = peek_reg(tracee, CURRENT, SYSARG_3);`n" +
        "`t`tconst char *fast_ipc = getenv(`"PROOT_LUNET_FAST_IPC`");`n" +
        "`t`tif (!(fast_ipc != NULL && fast_ipc[0] == '1' && fast_ipc[1] == '\0') && domain == AF_NETLINK && protocol == NETLINK_ROUTE) {"
    $enterSrc2 = [IO.File]::ReadAllText($enterC)
    foreach ($a in @($enterFastIncOld, $enterFastSocketOld)) {
        if ($enterSrc2.Split(@($a), [StringSplitOptions]::None).Count -ne 2) { throw "PRoot seccomp-fast-ipc-fstat enter.c patch: anchor not found exactly once ($a)" }
    }
    $enterSrc2 = $enterSrc2.Replace($enterFastIncOld, $enterFastIncNew).Replace($enterFastSocketOld, $enterFastSocketNew)
    [IO.File]::WriteAllText($enterC, $enterSrc2, [Text.UTF8Encoding]::new($false))

    $l2sC = Join-Path $ps 'extension\link2symlink\link2symlink.c'
    $l2sSrc = [IO.File]::ReadAllText($l2sC)
    $l2sOld = "`tcase INITIALIZATION: {`n" +
        "`t`t/* List of syscalls handled by this extensions.  */`n" +
        "`t`tstatic FilteredSysnum filtered_sysnums[] = {`n" +
        "`t`t`t{ PR_link,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_linkat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_unlink,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_unlinkat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_fstat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_fstat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_fstatat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_lstat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_lstat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_newfstatat,`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_stat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_stat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_rename,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_renameat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_renameat2,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_getdents,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_getdents64,`tFILTER_SYSEXIT },`n" +
        "`t`t`tFILTERED_SYSNUM_END,`n" +
        "`t`t};`n" +
        "`t`textension->filtered_sysnums = filtered_sysnums;`n" +
        "`t`treturn 0;`n" +
        "`t}"
    $l2sNew = "`tcase INITIALIZATION: {`n" +
        "`t`t/* List of syscalls handled by this extensions.  */`n" +
        "`t`tstatic FilteredSysnum filtered_sysnums[] = {`n" +
        "`t`t`t{ PR_link,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_linkat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_unlink,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_unlinkat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_fstat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_fstat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_fstatat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_lstat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_lstat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_newfstatat,`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_stat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_stat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_rename,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_renameat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_renameat2,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_getdents,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_getdents64,`tFILTER_SYSEXIT },`n" +
        "`t`t`tFILTERED_SYSNUM_END,`n" +
        "`t`t};`n" +
        "`t`tstatic FilteredSysnum filtered_sysnums_fast[] = {`n" +
        "`t`t`t{ PR_link,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_linkat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_unlink,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_unlinkat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_fstatat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_lstat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_lstat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_newfstatat,`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_stat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_stat64,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_rename,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_renameat,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_renameat2,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_getdents,`t`tFILTER_SYSEXIT },`n" +
        "`t`t`t{ PR_getdents64,`tFILTER_SYSEXIT },`n" +
        "`t`t`tFILTERED_SYSNUM_END,`n" +
        "`t`t};`n" +
        "`t`tconst char *fast_ipc = getenv(`"PROOT_LUNET_FAST_IPC`");`n" +
        "`t`textension->filtered_sysnums = (fast_ipc != NULL && fast_ipc[0] == '1' && fast_ipc[1] == '\0')`n" +
        "`t`t`t? filtered_sysnums_fast : filtered_sysnums;`n" +
        "`t`treturn 0;`n" +
        "`t}"
    if ($l2sSrc.Split(@($l2sOld), [StringSplitOptions]::None).Count -ne 2) { throw 'PRoot seccomp-fast-ipc-fstat link2symlink.c patch: anchor not found exactly once' }
    $l2sSrc = $l2sSrc.Replace($l2sOld, $l2sNew)
    [IO.File]::WriteAllText($l2sC, $l2sSrc, [Text.UTF8Encoding]::new($false))

    # Lunet patch 3 (+ patch 4 seccomp BPF integration): narrow Android aarch64 seccomp BPF filtering
    # for PR_ioctl, PR_prctl, PR_sendto (args[4] != NULL), and opt-in PROOT_LUNET_FAST_IPC=1 bypass.
    $seccompC = Join-Path $ps 'syscall\seccomp.c'
    $seccompSrc = [IO.File]::ReadAllText($seccompC)
    $secIncAnchor = "#include <sys/prctl.h>     /* prctl(2), PR_* */`n"
    $secIncNew = $secIncAnchor +
        "#include <stdlib.h>        /* getenv(3), */`n" +
        "#include <linux/ioctl.h>   /* _IOW, */`n" +
        "#include <linux/sockios.h> /* SIOCGIFINDEX, */`n" +
        "#include <sys/ioctl.h>     /* TCGETS2, TCSETS2, TCSETSW2, TCSETSF2, */`n" +
        "#include <termios.h>       /* TCSETS, */`n"
    $secHelperAnchor = "static int end_arch_section(struct sock_fprog *program, size_t nb_traced_syscalls)`n"
    $secHelper = @"
static bool lunet_fast_ipc_enabled(void)
{
	static int cached = -1;
	if (cached < 0) {
		const char *v = getenv("PROOT_LUNET_FAST_IPC");
		cached = (v != NULL && v[0] == '1' && v[1] == '\0') ? 1 : 0;
	}
	return cached == 1;
}

static bool lunet_skip_fast_ipc_proot_sysnum(Sysnum sysnum)
{
	if (!lunet_fast_ipc_enabled())
		return false;
	switch (sysnum) {
	case PR_recvfrom:
	case PR_recvmsg:
	case PR_sendmsg:
	case PR_sendmmsg:
	case PR_socket:
		return true;
	default:
		return false;
	}
}

#if defined(__ANDROID__) && defined(__aarch64__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__
#ifndef PR_GET_AUXV
#define PR_GET_AUXV 0x41555856
#endif
static const uint32_t lunet_traced_ioctls[] = {
	(uint32_t) SIOCGIFINDEX,
	(uint32_t) (TCSETS + 2),
	(uint32_t) TCGETS2,
	(uint32_t) TCSETS2,
	(uint32_t) TCSETSW2,
	(uint32_t) TCSETSF2,
	(uint32_t) _IOW(0x94, 9, int),
};
static const uint32_t lunet_traced_prctls[] = {
	(uint32_t) PR_SET_DUMPABLE,
	(uint32_t) PR_SET_SECCOMP,
	(uint32_t) PR_SET_NO_NEW_PRIVS,
	(uint32_t) PR_GET_NO_NEW_PRIVS,
	(uint32_t) PR_GET_AUXV,
};

static size_t lunet_arg_filter_insns(size_t count)
{
	/* 1 JEQ(nr) + 1 LD(arg_lo32) + 2*count (JEQ+RET TRACE) + 1 RET ALLOW */
	return 3 + 2 * count;
}

#define LUNET_NONZERO_ARG64_INSNS 7

static size_t lunet_filtered_sysnum_insns(uint32_t arch, Sysnum sysnum, int flags)
{
	if (arch == AUDIT_ARCH_AARCH64) {
		if (sysnum == PR_ioctl)
			return lunet_arg_filter_insns(sizeof(lunet_traced_ioctls) / sizeof(lunet_traced_ioctls[0]));
		if (sysnum == PR_prctl && (flags & FILTER_SYSEXIT) == 0)
			return lunet_arg_filter_insns(sizeof(lunet_traced_prctls) / sizeof(lunet_traced_prctls[0]));
		if (sysnum == PR_sendto && (flags & FILTER_SYSEXIT) == 0 && lunet_fast_ipc_enabled())
			return LUNET_NONZERO_ARG64_INSNS;
	}
	return LENGTH_TRACE_SYSCALL;
}

static int add_trace_syscall_if_arg_nonzero_64(struct sock_fprog *program, word_t syscall, int flag,
					       size_t arg_index)
{
	uint32_t arg_lo = (uint32_t) (offsetof(struct seccomp_data, args) + arg_index * sizeof(uint64_t));
	uint32_t arg_hi = arg_lo + sizeof(uint32_t);
	struct sock_filter insns[LUNET_NONZERO_ARG64_INSNS] = {
		BPF_JUMP(BPF_JMP + BPF_JEQ + BPF_K, (uint32_t) syscall, 0, 6),
		BPF_STMT(BPF_LD + BPF_W + BPF_ABS, arg_lo),
		BPF_JUMP(BPF_JMP + BPF_JEQ + BPF_K, 0, 0, 2),
		BPF_STMT(BPF_LD + BPF_W + BPF_ABS, arg_hi),
		BPF_JUMP(BPF_JMP + BPF_JEQ + BPF_K, 0, 1, 0),
		BPF_STMT(BPF_RET + BPF_K, SECCOMP_RET_TRACE + flag),
		BPF_STMT(BPF_RET + BPF_K, SECCOMP_RET_ALLOW),
	};

	if (syscall > UINT32_MAX)
		return -ERANGE;

	return add_statements(program, LUNET_NONZERO_ARG64_INSNS, insns);
}

static int add_trace_syscall_arg_list(struct sock_fprog *program, word_t syscall, int flag,
				      size_t arg_index, const uint32_t *values, size_t count)
{
	size_t skip = 2 + 2 * count;
	uint32_t arg_off = (uint32_t) (offsetof(struct seccomp_data, args) + arg_index * sizeof(uint64_t));
	struct sock_filter head[2];
	struct sock_filter tail[1];
	size_t i;
	int status;

	if (syscall > UINT32_MAX || skip > UINT8_MAX)
		return -ERANGE;

	head[0] = (struct sock_filter) BPF_JUMP(BPF_JMP + BPF_JEQ + BPF_K, (uint32_t) syscall, 0, (uint8_t) skip);
	head[1] = (struct sock_filter) BPF_STMT(BPF_LD + BPF_W + BPF_ABS, arg_off);
	status = add_statements(program, 2, head);
	if (status < 0)
		return status;

	for (i = 0; i < count; i++) {
		struct sock_filter pair[2] = {
			BPF_JUMP(BPF_JMP + BPF_JEQ + BPF_K, values[i], 0, 1),
			BPF_STMT(BPF_RET + BPF_K, SECCOMP_RET_TRACE + flag),
		};
		status = add_statements(program, 2, pair);
		if (status < 0)
			return status;
	}

	tail[0] = (struct sock_filter) BPF_STMT(BPF_RET + BPF_K, SECCOMP_RET_ALLOW);
	return add_statements(program, 1, tail);
}
#else
static size_t lunet_filtered_sysnum_insns(uint32_t arch UNUSED, Sysnum sysnum UNUSED, int flags UNUSED)
{
	return LENGTH_TRACE_SYSCALL;
}
#endif

"@
    $secHelper = $secHelper.Replace("`r`n", "`n")
    $secEndOld = "`t/* Sanity check, see start_arch_section().  */`n" +
        "`tif (   talloc_array_length(program->filter) - program->len`n" +
        "`t    != LENGTH_END_SECTION + nb_traced_syscalls * LENGTH_TRACE_SYSCALL)`n" +
        "`t`treturn -ERANGE;"
    $secEndNew = "`t/* Sanity check, see start_arch_section().  */`n" +
        "`tif (   talloc_array_length(program->filter) - program->len`n" +
        "`t    != LENGTH_END_SECTION + nb_traced_syscalls)`n" +
        "`t`treturn -ERANGE;"
    $secStartOld = "`tconst size_t section_length = LENGTH_END_SECTION +`n" +
        "`t`t`t`t`tnb_traced_syscalls * LENGTH_TRACE_SYSCALL;"
    $secStartNew = "`tconst size_t section_length = LENGTH_END_SECTION + nb_traced_syscalls;"
    $secCountOld = "`t`t`t`tif (syscall != SYSCALL_AVOIDER)`n" +
        "`t`t`t`t`tnb_traced_syscalls++;"
    $secCountNew = "`t`t`t`tif (syscall != SYSCALL_AVOIDER)`n" +
        "`t`t`t`t`tnb_traced_syscalls += lunet_filtered_sysnum_insns(seccomp_archs[i].value, sysnums[k].value, sysnums[k].flags);"
    $secEmitOld = "`t`t`t`t/* Filter: trace if handled syscall */`n" +
        "`t`t`t`tstatus = add_trace_syscall(&program, syscall, sysnums[k].flags);"
    $secEmitNew = "`t`t`t`t/* Filter: trace if handled syscall */`n" +
        "#if defined(__ANDROID__) && defined(__aarch64__) && __BYTE_ORDER__ == __ORDER_LITTLE_ENDIAN__`n" +
        "`t`t`t`tif (seccomp_archs[i].value == AUDIT_ARCH_AARCH64 && sysnums[k].value == PR_ioctl)`n" +
        "`t`t`t`t`tstatus = add_trace_syscall_arg_list(&program, syscall, sysnums[k].flags, 1, lunet_traced_ioctls, sizeof(lunet_traced_ioctls) / sizeof(lunet_traced_ioctls[0]));`n" +
        "`t`t`t`telse if (seccomp_archs[i].value == AUDIT_ARCH_AARCH64 && sysnums[k].value == PR_prctl && (sysnums[k].flags & FILTER_SYSEXIT) == 0)`n" +
        "`t`t`t`t`tstatus = add_trace_syscall_arg_list(&program, syscall, sysnums[k].flags, 0, lunet_traced_prctls, sizeof(lunet_traced_prctls) / sizeof(lunet_traced_prctls[0]));`n" +
        "`t`t`t`telse if (seccomp_archs[i].value == AUDIT_ARCH_AARCH64 && sysnums[k].value == PR_sendto && (sysnums[k].flags & FILTER_SYSEXIT) == 0 && lunet_fast_ipc_enabled())`n" +
        "`t`t`t`t`tstatus = add_trace_syscall_if_arg_nonzero_64(&program, syscall, sysnums[k].flags, 4);`n" +
        "`t`t`t`telse`n" +
        "#endif`n" +
        "`t`t`t`tstatus = add_trace_syscall(&program, syscall, sysnums[k].flags);"
    $secMergeOld = "`t/* Add the sysnums required by PRoot to the list of filtered`n" +
        "`t * sysnums.  TODO: only if path translation is required.  */`n" +
        "`tstatus = merge_filtered_sysnums(tracee->ctx, &filtered_sysnums, proot_sysnums);"
    $secMergeNew = "`t/* Add the sysnums required by PRoot to the list of filtered`n" +
        "`t * sysnums (skipping fast-IPC bypassed socket syscalls when opted in).  */`n" +
        "`tif (lunet_fast_ipc_enabled()) {`n" +
        "`t`tsize_t i;`n" +
        "`t`tfor (i = 0; proot_sysnums[i].value != PR_void; i++) {`n" +
        "`t`t`tif (lunet_skip_fast_ipc_proot_sysnum(proot_sysnums[i].value))`n" +
        "`t`t`t`tcontinue;`n" +
        "`t`t`tFilteredSysnum one[2] = { proot_sysnums[i], FILTERED_SYSNUM_END };`n" +
        "`t`t`tstatus = merge_filtered_sysnums(tracee->ctx, &filtered_sysnums, one);`n" +
        "`t`t`tif (status < 0)`n" +
        "`t`t`t`treturn status;`n" +
        "`t`t}`n" +
        "`t`tstatus = 0;`n" +
        "`t} else`n" +
        "`tstatus = merge_filtered_sysnums(tracee->ctx, &filtered_sysnums, proot_sysnums);"
    $secFlagsOld = "`tfor (i = 0; proot_sysnums[i].value != PR_void; i++) {`n" +
        "`t`tif (proot_sysnums[i].value == sysnum)`n" +
        "`t`t`tflags |= proot_sysnums[i].flags;`n" +
        "`t}"
    $secFlagsNew = "`tfor (i = 0; proot_sysnums[i].value != PR_void; i++) {`n" +
        "`t`tif (lunet_skip_fast_ipc_proot_sysnum(proot_sysnums[i].value))`n" +
        "`t`t`tcontinue;`n" +
        "`t`tif (proot_sysnums[i].value == sysnum)`n" +
        "`t`t`tflags |= proot_sysnums[i].flags;`n" +
        "`t}"
    foreach ($a in @($secIncAnchor, $secHelperAnchor, $secEndOld, $secStartOld, $secCountOld, $secEmitOld, $secMergeOld, $secFlagsOld)) {
        if ($seccompSrc.Split(@($a), [StringSplitOptions]::None).Count -ne 2) { throw "PRoot seccomp-ioctl-prctl-fastpath patch: anchor not found exactly once ($a)" }
    }
    $seccompSrc = $seccompSrc.Replace($secIncAnchor, $secIncNew).Replace($secHelperAnchor, $secHelper + $secHelperAnchor).Replace($secEndOld, $secEndNew).Replace($secStartOld, $secStartNew).Replace($secCountOld, $secCountNew).Replace($secEmitOld, $secEmitNew).Replace($secMergeOld, $secMergeNew).Replace($secFlagsOld, $secFlagsNew)
    [IO.File]::WriteAllText($seccompC, $seccompSrc, [Text.UTF8Encoding]::new($false))

    $target = "--target=aarch64-linux-android$Api"
    # Path-independent, timestamp-free output: map the build root away and drop build ids.
    $repro = @("-ffile-prefix-map=$Root=.", "-fdebug-prefix-map=$Root=.", '-g0', '-Wno-unused-command-line-argument')
    $common = @($target) + $repro + @('-D_FILE_OFFSET_BITS=64', '-D_GNU_SOURCE', '-O2', '-fPIC')

    # talloc (static, single translation unit; replace.h is Lunet's own minimal shim, not Samba's lib/replace).
    $tallocO = Join-Path $obj 'talloc.o'
    $parts = $TallocVersion.Split('.')
    Invoke-Tool $clang ($common + @("-I$shim", "-I$ts", "-DTALLOC_BUILD_VERSION_MAJOR=$($parts[0])",
        "-DTALLOC_BUILD_VERSION_MINOR=$($parts[1])", "-DTALLOC_BUILD_VERSION_RELEASE=$($parts[2])",
        '-c', (Join-Path $ts 'talloc.c'), '-o', $tallocO))
    $tallocInc = Join-Path $obj 'talloc-include'
    [void][IO.Directory]::CreateDirectory($tallocInc)
    Copy-Item -LiteralPath (Join-Path $ts 'talloc.h') -Destination $tallocInc

    # build.h: same content src/GNUmakefile generates; both feature probes link on android-29.
    $features = foreach ($f in @('process_vm', 'seccomp_filter')) {
        $probe = Join-Path $obj ".check_$f"
        $ErrorActionPreference = 'Continue'
        & $clang @common (Join-Path $ps ".check_$f.c") -o $probe 2>&1 | Out-Null
        $ErrorActionPreference = 'Stop'
        if ($LASTEXITCODE -eq 0) { "#define HAVE_$($f.ToUpperInvariant())" } else { throw "feature probe $f failed for android-$Api" }
    }
    $buildH = @('/* This file is auto-generated, edit at your own risk.  */', '#ifndef BUILD_H', '#define BUILD_H',
        '#undef VERSION', "#define VERSION `"$ProotVersion`"") + $features + @('#endif /* BUILD_H */')
    [IO.File]::WriteAllText((Join-Path $obj 'build.h'), (($buildH -join "`n") + "`n"), [Text.Encoding]::ASCII)

    # Loader (freestanding, fixed address from arch.h; 64-bit only, see docs).
    $loaderAddr = (& $clang $target -E -dM -DNO_LIBC_HEADER (Join-Path $ps 'arch.h') | Select-String -Pattern '^#define LOADER_ADDRESS (\S+)$').Matches[0].Groups[1].Value
    if (-not $loaderAddr) { throw 'LOADER_ADDRESS not found in arch.h' }
    $loaderFlags = $common + @("-I$obj", "-I$ps", '-ffreestanding')
    $loaderObjs = @()
    foreach ($pair in @(@('loader/loader.c', 'loader.o'), @('loader/assembly.S', 'assembly.o'))) {
        $o = Join-Path $obj $pair[1]
        Invoke-Tool $clang ($loaderFlags + @('-c', (Join-Path $ps $pair[0]), '-o', $o))
        $loaderObjs += $o
    }
    $loader = Join-Path $obj 'loader'
    Invoke-Tool $clang (@($target) + $repro + @('-o', $loader) + $loaderObjs +
        @('-static', '-nostdlib', "-Wl,--build-id=none,-Ttext=$loaderAddr,--rosegment,-z,noexecstack"))

    # loader-info.c (HAS_POKEDATA_WORKAROUND on arm64): offset of pokedata_workaround from _start.
    $syms = @{}
    foreach ($line in (& $readelf -s $loader)) {
        $f = ($line.Trim() -split '\s+')
        if ($f.Count -ge 8 -and ($f[7] -ceq 'pokedata_workaround' -or $f[7] -ceq '_start')) { $syms[$f[7]] = [Convert]::ToInt64($f[1], 16) }
    }
    if ($syms.Count -ne 2) { throw 'loader symbols pokedata_workaround/_start not found' }
    $info = "#include <unistd.h>`nconst ssize_t offset_to_pokedata_workaround=$($syms['pokedata_workaround'] - $syms['_start']);`n"
    $infoC = Join-Path $obj 'loader-info.c'
    [IO.File]::WriteAllText($infoC, $info, [Text.Encoding]::ASCII)

    # PRoot itself.
    # Windows PowerShell 5 strips embedded quotes from native arguments, so the string define goes
    # through a forced include instead of -DPROOT_UNBUNDLE_LOADER="...".
    $cfg = Join-Path $obj 'lunet-proot-config.h'
    [IO.File]::WriteAllText($cfg, "#define PROOT_UNBUNDLE_LOADER `"$UnbundledLoaderDir`"`n", [Text.Encoding]::ASCII)
    $cflags = $common + @("-I$obj", "-I$ps", "-I$tallocInc", '-Wall', '-Wextra', '-Wno-unused-parameter',
        '-DARG_MAX=131072', '-include', $cfg,
        # ashmem_memfd.c uses strcmp/memset without <string.h>; NDK clang rejects implicit declarations.
        '-include', 'string.h')
    $objects = @()
    foreach ($o in $ProotObjects) {
        $dst = Join-Path $obj ($o.Replace('/', '_') + '.o')
        Invoke-Tool $clang ($cflags + @('-c', (Join-Path $ps "$o.c"), '-o', $dst))
        $objects += $dst
    }
    $infoO = Join-Path $obj 'loader-info.o'
    Invoke-Tool $clang ($cflags + @('-c', $infoC, '-o', $infoO))
    $proot = Join-Path $obj 'proot'
    Invoke-Tool $clang (@($target) + $repro + @('-o', $proot) + $objects + @($infoO, $tallocO) +
        @('-Wl,--build-id=none,-z,noexecstack,-z,relro,-z,now', '-pie'))

    Copy-Item -LiteralPath $proot -Destination (Join-Path $out 'libproot.so')
    Copy-Item -LiteralPath $loader -Destination (Join-Path $out 'libproot-loader.so')
    Invoke-Tool $strip @('--strip-all', (Join-Path $out 'libproot.so'))
    Invoke-Tool $strip @('--strip-all', (Join-Path $out 'libproot-loader.so'))

    # Sanity: libproot.so must not need libtalloc.so at run time; loader must be static at LOADER_ADDRESS.
    $dyn = (& $readelf -d (Join-Path $out 'libproot.so')) -join "`n"
    if ($dyn -match 'talloc') { throw 'libproot.so still depends on a shared talloc' }
    $loaderDyn = (& $readelf -l (Join-Path $out 'libproot-loader.so')) -join "`n"
    if ($loaderDyn -match 'INTERP|DYNAMIC') { throw 'libproot-loader.so is not static' }

    $outputs = [ordered]@{}
    foreach ($n in @('libproot.so', 'libproot-loader.so')) {
        $outputs[$n] = (Get-FileHash -LiteralPath (Join-Path $out $n) -Algorithm SHA256).Hash.ToLowerInvariant()
    }
    $manifest = [ordered]@{
        schema = 'lunet.proot-build.v1'; ndk = $NdkRevision; api = $Api; abi = 'arm64-v8a'
        prootVersion = $ProotVersion; tallocVersion = $TallocVersion; unbundledLoaderDir = $UnbundledLoaderDir
        prootPatches = @('execveat-absolute-path', 'sigsegv-spf-accerr', 'seccomp-ioctl-prctl-fastpath', 'seccomp-fast-ipc-fstat')
        sources = @($Pins.Keys | ForEach-Object { [ordered]@{ file = $_; url = $Pins[$_][0]; sha256 = $Pins[$_][1]; license = $Pins[$_][2] } })
        outputs = $outputs
    }
    [IO.File]::WriteAllText((Join-Path $out 'proot-build-manifest.json'), ($manifest | ConvertTo-Json -Depth 5), [Text.UTF8Encoding]::new($false))
    Copy-Item -LiteralPath $PSCommandPath -Destination (Join-Path $out 'sources\build-proot.ps1')
    $sourceShim = Join-Path $out 'sources\talloc-shim'
    [void][IO.Directory]::CreateDirectory($sourceShim)
    Copy-Item -LiteralPath (Join-Path $shim 'replace.h') -Destination $sourceShim
    return $outputs
}

$first = Build-Once (Join-Path $WorkRoot 'a')
if ($Verify) {
    $second = Build-Once (Join-Path $WorkRoot 'b')
    foreach ($n in $first.Keys) {
        if ($first[$n] -cne $second[$n]) { throw "not reproducible: $n $($first[$n]) vs $($second[$n])" }
    }
    Write-Output 'reproducible: a and b outputs are byte-identical'
}
foreach ($n in $first.Keys) { Write-Output "$($first[$n])  $n" }
Write-Output "out: $(Join-Path $WorkRoot 'a\out')"
