/*
 * Host verification suite for liblunet-vfs.so:
 *   1. Rootfs path rewriting (open/stat/access/opendir/mkdir/rename/unlink)
 *   2. Longest-prefix bind priority (/run/lunet vs /run/lunet/nested)
 *   3. In-guest absolute symlink resolution (must never escape rootfs!)
 *   4. chdir + getcwd host->guest reverse translation
 *   5. AF_UNIX socket bind/connect rewriting (/run/lunet/test.sock)
 *   6. Real kernel seccomp-BPF filter trapping SYS_setuid (SECCOMP_RET_TRAP -> SIGSYS):
 *      verifies liblunet-vfs.so's SIGSYS handler intercepts it cleanly without dying (exit 159)!
 */
#define _GNU_SOURCE
#include <arpa/inet.h>
#include <assert.h>
#include <dirent.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <grp.h>
#include <ifaddrs.h>
#include <linux/audit.h>
#include <linux/filter.h>
#include <linux/seccomp.h>
#include <net/if.h>
#include <netdb.h>
#include <netinet/in.h>
#include <pthread.h>
#include <pwd.h>
#include <sched.h>
#include <signal.h>
#include <stddef.h>
#include <stdatomic.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/file.h>
#include <sys/inotify.h>
#include <sys/ipc.h>
#include <sys/mman.h>
#include <sys/prctl.h>
#include <sys/sem.h>
#include <sys/shm.h>
#include <sys/socket.h>
#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/time.h>
#include <sys/un.h>
#include <sys/wait.h>
#include <unistd.h>
#include <utime.h>

static char g_self_host_bin[1024];

static void test_metadata_flags(void)
{
	struct stat st;
	struct stat64 large;
	struct statx sx;
	int dir = open("/etc", O_RDONLY | O_DIRECTORY | O_CLOEXEC);
	assert(dir >= 0);
	/* AT_EMPTY_PATH permits an empty name. A non-empty name still needs
	 * guest lookup (including the guest-absolute target of link-abs). */
	assert(fstatat(dir, "", &st, AT_EMPTY_PATH) == 0 && S_ISDIR(st.st_mode));
	assert(fstatat64(dir, "", &large, AT_EMPTY_PATH) == 0 && S_ISDIR(large.st_mode));
	assert(statx(dir, "", AT_EMPTY_PATH, STATX_TYPE, &sx) == 0 && S_ISDIR(sx.stx_mode));
	assert(fstatat(dir, "", &st, 0) == -1 && errno == ENOENT);
	assert(fstatat(dir, "link-abs", &st, AT_EMPTY_PATH) == 0 && st.st_size == (off_t)strlen("hello-rootfs\n"));
	assert(fstatat64(dir, "/etc/link-abs", &large, AT_EMPTY_PATH) == 0 && large.st_size == st.st_size);
	assert(statx(dir, "/etc/link-abs", AT_EMPTY_PATH, STATX_SIZE, &sx) == 0 && sx.stx_size == (size_t)st.st_size);
	assert(statx(dir, "link-abs", AT_EMPTY_PATH | AT_SYMLINK_NOFOLLOW, STATX_TYPE, &sx) == 0);
	assert(S_ISLNK(sx.stx_mode));
	assert(fstatat(dir, "/run/lunet/override/marker.txt", &st, AT_EMPTY_PATH) == 0);
	assert(st.st_size == (off_t)strlen("from-override\n"));
	assert(fstatat(-1, "link-abs", &st, AT_EMPTY_PATH) == -1 && errno == EBADF);
	assert(close(dir) == 0);
	puts("PASS test_metadata_flags");
}

static void test_metadata_cycle(void)
{
	struct stat st;
	struct stat64 large;
	struct statx sx;
	const char *loop = "/lunet-test-metadata-loop";
	const char *child = "/lunet-test-metadata-loop/item";
	assert(symlink(loop, loop) == 0);
	assert(stat(loop, &st) == -1 && errno == ELOOP);
	assert(statx(AT_FDCWD, loop, 0, STATX_TYPE, &sx) == -1 && errno == ELOOP);
	assert(statx(AT_FDCWD, loop, 0, STATX_SIZE, &sx) == -1 && errno == ELOOP);
	assert(statx(AT_FDCWD, loop, AT_STATX_DONT_SYNC, STATX_TYPE, &sx) == -1 && errno == ELOOP);
	assert(fstatat(AT_FDCWD, loop, &st, AT_NO_AUTOMOUNT) == -1 && errno == ELOOP);
	assert(fstatat64(AT_FDCWD, loop, &large, AT_EMPTY_PATH) == -1 && errno == ELOOP);
	/* Invalid arguments are rejected before name resolution. */
	assert(fstatat(AT_FDCWD, loop, &st, AT_REMOVEDIR) == -1 && errno == EINVAL);
	assert(statx(AT_FDCWD, loop, AT_STATX_SYNC_TYPE, STATX_SIZE, &sx) == -1 && errno == EINVAL);
	assert(statx(AT_FDCWD, loop, 0, STATX__RESERVED, &sx) == -1 && errno == EINVAL);
	assert(fstatat(AT_FDCWD, loop, &st, AT_SYMLINK_NOFOLLOW) == 0 && S_ISLNK(st.st_mode));
	assert(fstatat64(AT_FDCWD, child, &large, AT_SYMLINK_NOFOLLOW) == -1 && errno == ELOOP);
	assert(lstat(child, &st) == -1 && errno == ELOOP);
	assert(lstat64(child, &large) == -1 && errno == ELOOP);
	assert(statx(AT_FDCWD, child, AT_SYMLINK_NOFOLLOW, STATX_TYPE, &sx) == -1 && errno == ELOOP);
	assert(unlink(loop) == 0);
	puts("PASS test_metadata_cycle");
}

/* Exchange a regular file with a guest-absolute symlink. Both entries exist
 * throughout, so a following lookup must see one of the two complete files. */
static void *exchange_leaf(void *arg)
{
	int dir = *(int *)arg;
	for (unsigned i = 0; i < 4096; ++i)
		assert(syscall(SYS_renameat2, dir, "current", dir, "other", RENAME_EXCHANGE) == 0);
	return NULL;
}

static void test_metadata_exchange(void)
{
	assert(mkdir("/vfs-exchange", 0700) == 0);
	int dir = open("/vfs-exchange", O_DIRECTORY | O_RDONLY | O_CLOEXEC);
	assert(dir >= 0);
	int fd = openat(dir, "current", O_CREAT | O_EXCL | O_WRONLY, 0600);
	assert(fd >= 0 && write(fd, "one", 3) == 3 && close(fd) == 0);
	assert(syscall(SYS_symlinkat, "/run/lunet/override/marker.txt", dir, "other") == 0);
	pthread_t writer;
	assert(pthread_create(&writer, NULL, exchange_leaf, &dir) == 0);
	for (unsigned i = 0; i < 2048; ++i) {
		struct stat st;
		assert(stat("/vfs-exchange/current", &st) == 0 && S_ISREG(st.st_mode));
		assert(st.st_size == 3 || st.st_size == (off_t)strlen("from-override\n"));
	}
	assert(pthread_join(writer, NULL) == 0);
	assert(unlinkat(dir, "current", 0) == 0 && unlinkat(dir, "other", 0) == 0);
	assert(close(dir) == 0 && rmdir("/vfs-exchange") == 0);
	puts("PASS test_metadata_exchange");
}

/* Mutate the backing directory through raw *at calls, as a different process
 * would. Repeating a stat must see changes without any interposed write. */
static void test_lookup_changes(void)
{
	const char *file = "/vfs-lookup/tree/marker.txt";
	struct stat st;
	struct stat64 large;
	struct statx sx;
	assert(mkdir("/vfs-lookup", 0700) == 0);
	int dir = open("/vfs-lookup", O_DIRECTORY | O_RDONLY | O_CLOEXEC);
	assert(dir >= 0);
	assert(stat(file, &st) == -1 && errno == ENOENT);
	assert(syscall(SYS_mkdirat, dir, "tree", 0700) == 0);
	assert(stat(file, &st) == -1 && errno == ENOENT);
	int fd = syscall(SYS_openat, dir, "tree/marker.txt", O_CREAT | O_EXCL | O_WRONLY, 0600);
	assert(fd >= 0 && write(fd, "one", 3) == 3);
	assert(stat(file, &st) == 0 && st.st_size == 3);
	assert(write(fd, "two", 3) == 3 && close(fd) == 0);
	assert(stat(file, &st) == 0 && st.st_size == 6);
	assert(stat("/vfs-lookup//./tree/marker.txt", &st) == 0 && st.st_size == 6);
	assert(stat("/vfs-lookup/tree/marker.txt/more", &st) == -1 && errno == ENOTDIR);
	assert(syscall(SYS_renameat, dir, "tree", dir, "saved") == 0);
	assert(stat(file, &st) == -1 && errno == ENOENT);
	assert(syscall(SYS_symlinkat, "/run/lunet/override", dir, "tree") == 0);
	assert(stat(file, &st) == 0 && st.st_size == (off_t)strlen("from-override\n"));
	assert(fstatat(dir, "./tree/marker.txt", &st, 0) == 0 && st.st_size == (off_t)strlen("from-override\n"));
	assert(fstatat(dir, "tree", &st, AT_SYMLINK_NOFOLLOW) == 0 && S_ISLNK(st.st_mode));
	assert(syscall(SYS_unlinkat, dir, "tree", 0) == 0);
	assert(syscall(SYS_symlinkat, "saved", dir, "tree") == 0);
	assert(stat64(file, &large) == 0 && large.st_size == 6);
	assert(fstatat64(dir, "tree/marker.txt", &large, 0) == 0 && large.st_size == 6);
	assert(syscall(SYS_symlinkat, "/etc/lunet-test.txt", dir, "leaf") == 0);
	assert(stat("/vfs-lookup/leaf", &st) == 0 && st.st_size == (off_t)strlen("hello-rootfs\n"));
	assert(stat64("/vfs-lookup/leaf", &large) == 0 && large.st_size == (off_t)strlen("hello-rootfs\n"));
	assert(lstat("/vfs-lookup/leaf", &st) == 0 && S_ISLNK(st.st_mode));
	assert(statx(dir, "leaf", 0, STATX_SIZE, &sx) == 0 && sx.stx_size == strlen("hello-rootfs\n"));
	assert(statx(dir, "leaf", 0, STATX_TYPE | STATX_SIZE, &sx) == 0);
	assert(S_ISREG(sx.stx_mode) && sx.stx_size == strlen("hello-rootfs\n"));
	assert(statx(dir, "leaf", AT_SYMLINK_NOFOLLOW, STATX_TYPE, &sx) == 0 && S_ISLNK(sx.stx_mode));
	assert(syscall(SYS_unlinkat, dir, "leaf", 0) == 0);
	assert(syscall(SYS_symlinkat, "/vfs-lookup/missing", dir, "leaf") == 0);
	assert(stat("/vfs-lookup/leaf", &st) == -1 && errno == ENOENT);
	assert(lstat("/vfs-lookup/leaf", &st) == 0 && S_ISLNK(st.st_mode));
	assert(unlink("/vfs-lookup/leaf") == 0);
	assert(syscall(SYS_symlinkat, "leaf", dir, "leaf") == 0);
	assert(stat("/vfs-lookup/leaf", &st) == -1 && errno == ELOOP);
	assert(unlink("/vfs-lookup/leaf") == 0);
	assert(unlink("/vfs-lookup/tree") == 0);
	assert(unlink("/vfs-lookup/saved/marker.txt") == 0);
	assert(rmdir("/vfs-lookup/saved") == 0);
	assert(close(dir) == 0 && rmdir("/vfs-lookup") == 0);
	/* A missing intermediate guest directory cannot hide a more specific mount. */
	assert(stat("/usr/lib/lunet/libfake.so", &st) == 0 && st.st_size == (off_t)strlen("from-apk-lib\n"));
	assert(stat("/run/lunet/override/marker.txt", &st) == 0 && st.st_size == (off_t)strlen("from-override\n"));
	assert(stat("/run/lunet/override-sibling/marker.txt", &st) == -1 && errno == ENOENT);
	assert(symlink("/etc", "/run/lunet/override/subdir") == 0);
	assert(stat("/run/lunet/override/subdir/lunet-test.txt", &st) == 0 && st.st_size == (off_t)strlen("hello-rootfs\n"));
	assert(unlink("/run/lunet/override/subdir") == 0);
	puts("PASS test_lookup_changes");
}

static void test_basic_vfs(void)
{
	/* File inside fake rootfs at /etc/lunet-test.txt */
	int fd = open("/etc/lunet-test.txt", O_RDONLY);
	assert(fd >= 0);
	char buf[64] = {0};
	ssize_t n = read(fd, buf, sizeof(buf) - 1);
	assert(n > 0 && strcmp(buf, "hello-rootfs\n") == 0);
	close(fd);

	struct stat st;
	assert(stat("/etc/lunet-test.txt", &st) == 0 && S_ISREG(st.st_mode));
	struct stat64 st64;
	assert(stat64("/etc/lunet-test.txt", &st64) == 0 && S_ISREG(st64.st_mode));
	assert(lstat64("/etc/link-abs", &st64) == 0 && S_ISLNK(st64.st_mode));
	struct dirent64 **namelist = NULL;
	int sc = scandir64("/etc", &namelist, NULL, alphasort64);
	assert(sc > 0);
	int saw_etc = 0;
	for (int i = 0; i < sc; i++) {
		if (strcmp(namelist[i]->d_name, "lunet-test.txt") == 0)
			saw_etc = 1;
		free(namelist[i]);
	}
	free(namelist);
	assert(saw_etc == 1);
	assert(access("/etc/lunet-test.txt", R_OK) == 0);
	assert(eaccess("/etc/lunet-test.txt", R_OK) == 0);
	assert(euidaccess("/etc/lunet-test.txt", R_OK) == 0);

	/* Absolute symlink inside rootfs: /etc/link-abs -> /etc/lunet-test.txt */
	fd = open("/etc/link-abs", O_RDONLY);
	assert(fd >= 0);
	memset(buf, 0, sizeof(buf));
	n = read(fd, buf, sizeof(buf) - 1);
	assert(n > 0 && strcmp(buf, "hello-rootfs\n") == 0);
	close(fd);

	/* Bound directory /run/lunet and nested longer-prefix bind /run/lunet/override */
	fd = open("/run/lunet/marker.txt", O_RDONLY);
	assert(fd >= 0);
	memset(buf, 0, sizeof(buf));
	n = read(fd, buf, sizeof(buf) - 1);
	assert(n > 0 && strcmp(buf, "from-runtime\n") == 0);
	close(fd);

	fd = open("/run/lunet/override/marker.txt", O_RDONLY);
	assert(fd >= 0);
	memset(buf, 0, sizeof(buf));
	n = read(fd, buf, sizeof(buf) - 1);
	assert(n > 0 && strcmp(buf, "from-override\n") == 0);
	close(fd);

	/* Android 11+ /data/app/~~b64==/pkg-pad==/ bind containing '=' characters */
	assert(eaccess("/usr/lib/lunet/libfake.so", R_OK) == 0);
	fd = open("/usr/lib/lunet/libfake.so", O_RDONLY);
	assert(fd >= 0);
	memset(buf, 0, sizeof(buf));
	n = read(fd, buf, sizeof(buf) - 1);
	assert(n > 0 && strcmp(buf, "from-apk-lib\n") == 0);
	close(fd);

	/* Write, rename, opendir, unlink inside bound dir */
	fd = open("/run/lunet/created.txt", O_WRONLY | O_CREAT | O_TRUNC, 0644);
	assert(fd >= 0);
	assert(write(fd, "ok", 2) == 2);
	close(fd);
	assert(rename("/run/lunet/created.txt", "/run/lunet/renamed.txt") == 0);
	DIR *d = opendir("/run/lunet");
	assert(d != NULL);
	int saw = 0;
	struct dirent *de;
	while ((de = readdir(d)) != NULL) {
		if (strcmp(de->d_name, "renamed.txt") == 0)
			saw = 1;
	}
	closedir(d);
	assert(saw == 1);
	assert(unlink("/run/lunet/renamed.txt") == 0);

	/* chdir + getcwd returns guest path, not host temp path */
	assert(chdir("/run/lunet") == 0);
	char cwd[512] = {0};
	assert(getcwd(cwd, sizeof(cwd)) != NULL);
	assert(strcmp(cwd, "/run/lunet") == 0);

	/* AF_UNIX bind + connect + accept under /run/lunet */
	int srv = socket(AF_UNIX, SOCK_STREAM, 0);
	assert(srv >= 0);
	struct sockaddr_un sa = {0};
	sa.sun_family = AF_UNIX;
	strcpy(sa.sun_path, "/run/lunet/vfs-test.sock");
	assert(bind(srv, (struct sockaddr *)&sa, sizeof(sa)) == 0);
	assert(listen(srv, 4) == 0);
	int cli = socket(AF_UNIX, SOCK_STREAM, 0);
	assert(cli >= 0);
	assert(connect(cli, (struct sockaddr *)&sa, sizeof(sa)) == 0);
	int acc = accept(srv, NULL, NULL);
	assert(acc >= 0);
	close(acc);
	close(cli);
	close(srv);
	assert(unlink("/run/lunet/vfs-test.sock") == 0);

	/* mkdtemp + mkostemp inside VFS bound directory */
	char dtmpl[] = "/run/lunet/vfs-dir-XXXXXX";
	assert(mkdtemp(dtmpl) == dtmpl);
	assert(strncmp(dtmpl, "/run/lunet/vfs-dir-", 19) == 0);
	assert(stat(dtmpl, &st) == 0 && S_ISDIR(st.st_mode));
	char ftmpl[128];
	snprintf(ftmpl, sizeof(ftmpl), "%s/tmp-XXXXXX.dat", dtmpl);
	int tfd = mkostemps(ftmpl, 4, O_CLOEXEC);
	assert(tfd >= 0);
	assert(write(tfd, "tmp", 3) == 3);
	close(tfd);
	assert(stat(ftmpl, &st) == 0 && st.st_size == 3);
	assert(unlink(ftmpl) == 0);
	assert(rmdir(dtmpl) == 0);

	puts("PASS test_basic_vfs");
}

static void *seccomp_thread_fn(void *arg)
{
	(void)arg;
	long rc = syscall(__NR_setuid, 0);
	assert(rc == 0);
	return (void *)42;
}

static void test_seccomp_sigsys_survival(void)
{
	/* Verify sigprocmask cannot mask SIGSYS away from our handler. */
	sigset_t all;
	sigfillset(&all);
	assert(sigprocmask(SIG_BLOCK, &all, NULL) == 0);
	sigset_t cur;
	sigemptyset(&cur);
	assert(sigprocmask(SIG_SETMASK, NULL, &cur) == 0);
	assert(!sigismember(&cur, SIGSYS));
	sigemptyset(&cur);
	assert(sigprocmask(SIG_SETMASK, &cur, NULL) == 0);

	/* Install a real kernel seccomp-BPF rule trapping SYS_setuid with SECCOMP_RET_TRAP.
	 * On Android untrusted_app, blocked syscalls raise SIGSYS and kill processes (exit 159).
	 * With liblunet-vfs.so's SIGSYS handler, syscall(SYS_setuid, 0) must return 0 safely
	 * across main thread, child processes (fork), and newly spawned threads (pthread_create). */
	assert(prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0);
	struct sock_filter filter[] = {
		BPF_STMT(BPF_LD | BPF_W | BPF_ABS, (offsetof(struct seccomp_data, nr))),
		BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, __NR_setuid, 1, 0),
		BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, __NR_accept, 0, 1),
		BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_TRAP),
		BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
	};
	struct sock_fprog prog = {
		.len = (unsigned short)(sizeof(filter) / sizeof(filter[0])),
		.filter = filter,
	};
	assert(prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog) == 0);

	long rc = syscall(__NR_setuid, 0);
	assert(rc == 0);

	pid_t pid = fork();
	assert(pid >= 0);
	if (pid == 0) {
		assert(syscall(__NR_setuid, 0) == 0);
		_exit(0);
	}
	int status = 0;
	assert(waitpid(pid, &status, 0) == pid);
	assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);

	pthread_t tid;
	assert(pthread_create(&tid, NULL, seccomp_thread_fn, NULL) == 0);
	void *res = NULL;
	assert(pthread_join(tid, &res) == 0 && res == (void *)42);

	/* Verify accept() succeeds via accept4() even while __NR_accept is trapped by seccomp. */
	int srv = socket(AF_UNIX, SOCK_STREAM, 0);
	assert(srv >= 0);
	struct sockaddr_un sa = {0};
	sa.sun_family = AF_UNIX;
	strcpy(sa.sun_path, "/run/lunet/vfs-seccomp-accept.sock");
	assert(bind(srv, (struct sockaddr *)&sa, sizeof(sa)) == 0);
	assert(listen(srv, 2) == 0);
	int cli = socket(AF_UNIX, SOCK_STREAM, 0);
	assert(cli >= 0);
	assert(connect(cli, (struct sockaddr *)&sa, sizeof(sa)) == 0);
	int acc = accept(srv, NULL, NULL);
	assert(acc >= 0);
	close(acc);
	close(cli);
	close(srv);
	assert(unlink("/run/lunet/vfs-seccomp-accept.sock") == 0);

	puts("PASS test_seccomp_sigsys_survival");
}

union test_semun {
	int val;
	struct semid_ds *buf;
	unsigned short *array;
};

static void test_sysvipc_and_posix_shm(void)
{
	/* 1. POSIX shm_open / shm_unlink translated into bound /dev/shm */
	int sfd = shm_open("/lunet-vfs-posix-shm", O_CREAT | O_RDWR | O_TRUNC, 0600);
	assert(sfd >= 0);
	assert(ftruncate(sfd, 4096) == 0);
	char *pmap = mmap(NULL, 4096, PROT_READ | PROT_WRITE, MAP_SHARED, sfd, 0);
	assert(pmap != MAP_FAILED);
	strcpy(pmap, "posix-shm-ok");
	close(sfd);
	/* Verify it landed inside our bound host shm dir (NOT shadowed by /dev passthrough!). */
	const char *host_shm = getenv("TEST_HOST_SHM");
	assert(host_shm != NULL && host_shm[0] == '/');
	char host_shm_file[512];
	snprintf(host_shm_file, sizeof(host_shm_file), "%s/lunet-vfs-posix-shm", host_shm);
	struct stat hst;
	assert(stat(host_shm_file, &hst) == 0 && hst.st_size == 4096);
	int check_fd = open("/dev/shm/lunet-vfs-posix-shm", O_RDONLY);
	assert(check_fd >= 0);
	char check_buf[32] = {0};
	assert(read(check_fd, check_buf, 12) == 12 && strcmp(check_buf, "posix-shm-ok") == 0);
	close(check_fd);
	munmap(pmap, 4096);
	assert(shm_unlink("/lunet-vfs-posix-shm") == 0);
	assert(open("/dev/shm/lunet-vfs-posix-shm", O_RDONLY) < 0);

	/* 2. ftok() through VFS rootfs path */
	key_t k1 = ftok("/etc/lunet-test.txt", 'L');
	key_t k2 = ftok("/etc/link-abs", 'L');
	assert(k1 != (key_t)-1 && k1 == k2);

	/* 3. Cross-process SysV SHM (shmget/shmat/shmdt/shmctl) */
	int shmid = shmget(k1, 4096, IPC_CREAT | IPC_EXCL | 0600);
	assert(shmid > 0);
	assert(shmget(k1, 4096, IPC_CREAT | IPC_EXCL | 0600) == -1 && errno == EEXIST);
	assert(shmget(k1, 0, 0) == shmid);

	char *shm_p = shmat(shmid, NULL, 0);
	assert(shm_p != (void *)-1);
	strcpy(shm_p, "parent-init");

	struct shmid_ds sds;
	assert(shmctl(shmid, IPC_STAT, &sds) == 0);
	assert(sds.shm_segsz == 4096 && sds.shm_nattch == 1);

	pid_t child = fork();
	assert(child >= 0);
	if (child == 0) {
		int cid = shmget(k1, 0, 0);
		assert(cid == shmid);
		char *cp = shmat(cid, NULL, 0);
		assert(cp != (void *)-1);
		assert(strcmp(cp, "parent-init") == 0);
		strcpy(cp, "child-wrote");
		assert(shmdt(cp) == 0);
		_exit(0);
	}
	int st = 0;
	assert(waitpid(child, &st, 0) == child && WIFEXITED(st) && WEXITSTATUS(st) == 0);
	assert(strcmp(shm_p, "child-wrote") == 0);
	assert(shmctl(shmid, IPC_RMID, NULL) == 0);
	assert(shmdt(shm_p) == 0);

	/* 4. Cross-process SysV SEM (semget/semctl/semop/semtimedop + SEM_UNDO) */
	int semid = semget(k1, 2, IPC_CREAT | IPC_EXCL | 0600);
	assert(semid > 0);
	union test_semun su;
	unsigned short init_vals[2] = {0, 1};
	su.array = init_vals;
	assert(semctl(semid, 0, SETALL, su) == 0);
	assert(semctl(semid, 0, GETVAL) == 0);
	assert(semctl(semid, 1, GETVAL) == 1);

	/* Non-blocking acquire on sem 0 fails with EAGAIN */
	struct sembuf nb = { .sem_num = 0, .sem_op = -1, .sem_flg = IPC_NOWAIT };
	assert(semop(semid, &nb, 1) == -1 && errno == EAGAIN);

	/* Timed acquire on sem 0 times out with EAGAIN */
	struct timespec short_to = { .tv_sec = 0, .tv_nsec = 25000000 };
	struct sembuf wait0 = { .sem_num = 0, .sem_op = -1, .sem_flg = 0 };
	assert(semtimedop(semid, &wait0, 1, &short_to) == -1 && errno == EAGAIN);

	/* Cross-process wakeup + SEM_UNDO recovery on child exit */
	pid_t wchild = fork();
	assert(wchild >= 0);
	if (wchild == 0) {
		/* Acquire sem 1 with SEM_UNDO (drops 1 -> 0), then post sem 0 and exit! */
		struct sembuf ops[2] = {
			{ .sem_num = 1, .sem_op = -1, .sem_flg = SEM_UNDO },
			{ .sem_num = 0, .sem_op = 1,  .sem_flg = 0 },
		};
		assert(semop(semid, ops, 2) == 0);
		usleep(20000);
		_exit(0); /* _exit bypasses destructor; tests dead-PID SEM_UNDO reaping too! */
	}
	struct timespec long_to = { .tv_sec = 2, .tv_nsec = 0 };
	assert(semtimedop(semid, &wait0, 1, &long_to) == 0);
	assert(waitpid(wchild, &st, 0) == wchild && WIFEXITED(st) && WEXITSTATUS(st) == 0);

	/* Now child exited via _exit() holding sem 1 with SEM_UNDO; acquiring sem 1 must
	 * reap the dead child's SEM_UNDO adjustment (0 -> 1) and immediately succeed! */
	struct sembuf wait1 = { .sem_num = 1, .sem_op = -1, .sem_flg = IPC_NOWAIT };
	assert(semop(semid, &wait1, 1) == 0);
	assert(semctl(semid, 0, IPC_RMID) == 0);

	puts("PASS test_sysvipc_and_posix_shm");
}

struct mock_dns_server { int fd; atomic_int queries; };

static void *mock_dns_server_fn(void *arg)
{
	struct mock_dns_server *server = arg;
	int fd = server->fd;
	for (;;) {
		uint8_t req[512];
		struct sockaddr_in cli;
		socklen_t cl = sizeof(cli);
		ssize_t n = recvfrom(fd, req, sizeof(req), 0, (struct sockaddr *)&cli, &cl);
		if (n < 18)
			break;
		server->queries++;
		uint8_t resp[512 + 32];
		memcpy(resp, req, (size_t)n);
		resp[2] = 0x81; /* QR=1, RD=1 */
		resp[3] = 0x80; /* RA=1, RCODE=0 */
		resp[6] = 0;
		resp[7] = 2;
		size_t pos = (size_t)n;
		/* Answer: pointer to QNAME at offset 12, TYPE=A, CLASS=IN, TTL=60, RDLEN=4, 93.184.216.34 */
		resp[pos++] = 0xC0;
		resp[pos++] = 0x0C;
		resp[pos++] = 0x00;
		resp[pos++] = 0x01;
		resp[pos++] = 0x00;
		resp[pos++] = 0x01;
		resp[pos++] = 0x00;
		resp[pos++] = 0x00;
		resp[pos++] = 0x00;
		resp[pos++] = !memcmp(req + 12, "\004zero", 5) ? 0 : 60;
		resp[pos++] = 0x00;
		resp[pos++] = 0x04;
		resp[pos++] = 93;
		resp[pos++] = 184;
		resp[pos++] = 216;
		resp[pos++] = 34;
		memcpy(resp + pos, resp + n, 16);
		pos += 16;
		resp[pos - 1] = 35;
		resp[pos - 7] = 60;
		(void)sendto(fd, resp, pos, 0, (struct sockaddr *)&cli, cl);
	}
	return NULL;
}

/* A disconnected guest or a VPN with no DNS must not attempt a public query.
 * Restrict just the child so the following test can still use loopback UDP. */
static void test_dns_offline(void)
{
	assert(!rename("/etc/resolv.conf", "/etc/resolv.saved"));
	int empty = open("/etc/resolv.conf", O_CREAT | O_EXCL | O_WRONLY, 0600);
	assert(empty >= 0 && !close(empty));
	pid_t child = fork();
	assert(child >= 0);
	if (!child) {
		struct sock_filter filter[] = {
			BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, nr)),
			BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, SYS_socket, 0, 1),
			BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_KILL_PROCESS),
			BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
		};
		struct sock_fprog prog = { .len = sizeof(filter) / sizeof(*filter), .filter = filter };
		assert(!prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0));
		assert(!prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog));
		struct addrinfo *res = NULL;
		assert(getaddrinfo("offline.test", NULL, NULL, &res) == EAI_AGAIN);
		assert(!gethostbyname("offline.test") && h_errno == TRY_AGAIN);
		_exit(0);
	}
	int status;
	assert(waitpid(child, &status, 0) == child && WIFEXITED(status) && WEXITSTATUS(status) == 0);
	assert(!rename("/etc/resolv.saved", "/etc/resolv.conf"));
}

static void test_steam_content_dns(int steam, struct mock_dns_server *server, struct sockaddr_in addr)
{
	const char *host = "cache.example.steamcontent.com";
	assert(gethostbyname(host));
	int queries = server->queries;
	struct addrinfo hints = { .ai_socktype = SOCK_STREAM, .ai_flags = AI_CANONNAME };
	struct addrinfo *res = NULL;
	assert(!getaddrinfo(host, "https", &hints, &res));
	assert(res && res->ai_next && !res->ai_next->ai_next);
	assert(!strcmp(res->ai_canonname, host));
	struct sockaddr_in *sin = (struct sockaddr_in *)res->ai_addr;
	assert(ntohs(sin->sin_port) == 443);
	assert(sin->sin_addr.s_addr == inet_addr("93.184.216.34"));
	freeaddrinfo(res);
	assert(server->queries == queries + !steam);
	hints.ai_family = AF_INET6;
	assert(getaddrinfo(host, "https", &hints, &res) == EAI_NODATA);
	queries = server->queries;

	/* The app replaces this file when changing networks. The same router
	 * address on the new network must not preserve the previous result. */
	FILE *fp = fopen("/etc/resolv.next", "w");
	assert(fp && fputs("nameserver 127.0.0.1\n", fp) >= 0 && !fclose(fp));
	assert(!rename("/etc/resolv.next", "/etc/resolv.conf"));
	assert(gethostbyname(host) && server->queries == queries + 1);
	queries = server->queries;
	assert(gethostbyname("zero.example.steamcontent.com"));
	assert(gethostbyname("zero.example.steamcontent.com"));
	assert(server->queries == queries + 2);
	queries = server->queries;
	assert(gethostbyname("cache.example.steamcontent.com.invalid"));
	assert(gethostbyname("cache.example.steamcontent.com.invalid"));
	assert(server->queries == queries + 2);
	const char *regional[] = { "dl.steam.clngaa.com", "st.dl.eccdnx.com", "xz.pphimalayanrt.com" };
	for (size_t i = 0; i < sizeof(regional) / sizeof(*regional); i++) {
		queries = server->queries;
		assert(gethostbyname(regional[i]));
		assert(gethostbyname(regional[i]));
		assert(server->queries == queries + 1 + !steam);
	}
	queries = server->queries;
	assert(gethostbyname("other.dl.eccdnx.com"));
	assert(gethostbyname("other.dl.eccdnx.com"));
	assert(server->queries == queries + 2);
	if (!steam)
		return;

	/* A stalled primary gets a single query before the secondary responds. */
	int stalled = socket(AF_INET, SOCK_DGRAM | SOCK_NONBLOCK, 0);
	addr.sin_addr.s_addr = inet_addr("127.0.0.2");
	assert(stalled >= 0 && !bind(stalled, (struct sockaddr *)&addr, sizeof(addr)));
	assert(!rename("/etc/resolv.conf", "/etc/resolv.saved"));
	fp = fopen("/etc/resolv.conf", "w");
	assert(fp && fputs("nameserver 127.0.0.2\nnameserver 127.0.0.1\n", fp) >= 0 && !fclose(fp));
	char packet[512];
	for (int i = 0; i < 2; i++) {
		assert(gethostbyname(i ? "ST.DL.ECCDNX.COM" : host));
		assert(recv(stalled, packet, sizeof(packet), 0) > 0);
		assert(recv(stalled, packet, sizeof(packet), 0) == -1 && errno == EAGAIN);
	}
	close(stalled);
	assert(!rename("/etc/resolv.saved", "/etc/resolv.conf"));
	puts("PASS test_steam_content_dns");
}

static void test_vfs_dns(int steam)
{
	/* 1. VFS /etc/hosts resolution + named service ("http" -> 80) + AI_CANONNAME + AI_ADDRCONFIG */
	struct addrinfo hints;
	memset(&hints, 0, sizeof(hints));
	hints.ai_family = AF_INET;
	hints.ai_socktype = SOCK_STREAM;
	hints.ai_flags = AI_CANONNAME | AI_ADDRCONFIG;
	struct addrinfo *res = NULL;
	assert(getaddrinfo("vfs-alias.test", "http", &hints, &res) == 0 && res != NULL);
	struct sockaddr_in *sin = (struct sockaddr_in *)res->ai_addr;
	char ip[INET_ADDRSTRLEN] = {0};
	assert(inet_ntop(AF_INET, &sin->sin_addr, ip, sizeof(ip)) != NULL);
	assert(strcmp(ip, "10.20.30.40") == 0);
	assert(ntohs(sin->sin_port) == 80);
	assert(res->ai_canonname != NULL && strcmp(res->ai_canonname, "vfs-hosts-only.test") == 0);
	freeaddrinfo(res);

	/* 1b. >32 KiB /etc/services streaming lookup (by name and by alias) + numeric loopback AI_ADDRCONFIG */
	res = NULL;
	assert(getaddrinfo("vfs-hosts-only.test", "lunet-high-svc", &hints, &res) == 0 && res != NULL);
	sin = (struct sockaddr_in *)res->ai_addr;
	assert(ntohs(sin->sin_port) == 42424);
	assert(res->ai_canonname != NULL && strcmp(res->ai_canonname, "vfs-hosts-only.test") == 0);
	freeaddrinfo(res);

	res = NULL;
	assert(getaddrinfo("127.0.0.1", "lunet-high-alias", &hints, &res) == 0 && res != NULL);
	sin = (struct sockaddr_in *)res->ai_addr;
	assert(ntohs(sin->sin_port) == 42424);
	assert(res->ai_canonname != NULL);
	freeaddrinfo(res);

	struct addrinfo uhints;
	memset(&uhints, 0, sizeof(uhints));
	uhints.ai_family = AF_INET;
	uhints.ai_socktype = SOCK_DGRAM;
	res = NULL;
	assert(getaddrinfo("127.0.0.1", "lunet-high-udp", &uhints, &res) == 0 && res != NULL);
	sin = (struct sockaddr_in *)res->ai_addr;
	assert(ntohs(sin->sin_port) == 42425);
	freeaddrinfo(res);

	test_dns_offline();
	/* Resolve again after reconnection, with the same process and VFS. */
	int srv = socket(AF_INET, SOCK_DGRAM, 0);
	assert(srv >= 0);
	struct sockaddr_in bind_sa;
	memset(&bind_sa, 0, sizeof(bind_sa));
	bind_sa.sin_family = AF_INET;
	bind_sa.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
	bind_sa.sin_port = 0;
	assert(bind(srv, (struct sockaddr *)&bind_sa, sizeof(bind_sa)) == 0);
	socklen_t bl = sizeof(bind_sa);
	assert(getsockname(srv, (struct sockaddr *)&bind_sa, &bl) == 0);
	char port_str[16];
	snprintf(port_str, sizeof(port_str), "%u", (unsigned)ntohs(bind_sa.sin_port));
	setenv("LUNET_VFS_DNS_PORT", port_str, 1);

	pthread_t tid;
	struct mock_dns_server server = { .fd = srv };
	assert(pthread_create(&tid, NULL, mock_dns_server_fn, &server) == 0);
	const char *hint = "/run/lunet/steam-api.preferred";
	FILE *fp = fopen(hint, "w");
	assert(fp && fputs("93.184.216.35", fp) >= 0 && !fclose(fp));

	res = NULL;
	assert(getaddrinfo("steamconnecttest.example", "https", &hints, &res) == 0 && res != NULL);
	sin = (struct sockaddr_in *)res->ai_addr;
	memset(ip, 0, sizeof(ip));
	assert(inet_ntop(AF_INET, &sin->sin_addr, ip, sizeof(ip)) != NULL);
	assert(strcmp(ip, "93.184.216.34") == 0);
	assert(ntohs(sin->sin_port) == 443);
	assert(res->ai_canonname != NULL && strcmp(res->ai_canonname, "steamconnecttest.example") == 0);
	freeaddrinfo(res);

	struct hostent *he = gethostbyname("steamconnecttest.example");
	assert(he != NULL && he->h_addrtype == AF_INET && he->h_addr_list[0] != NULL);
	memset(ip, 0, sizeof(ip));
	assert(inet_ntop(AF_INET, he->h_addr_list[0], ip, sizeof(ip)) != NULL);
	assert(strcmp(ip, "93.184.216.34") == 0);

	for (int i = 0; i < 3; i++) {
		if (i == 1) {
			struct utimbuf stale = {1, 1};
			assert(!utime(hint, &stale));
		} else if (i == 2) {
			fp = fopen(hint, "w");
			assert(fp && fputs("192.0.2.1", fp) >= 0 && !fclose(fp));
		}
		assert(!getaddrinfo("api.steampowered.com", "https", &hints, &res));
		assert(res && res->ai_next && !res->ai_next->ai_next);
		int prefer = steam && i == 0;
		assert(((struct sockaddr_in *)res->ai_addr)->sin_addr.s_addr ==
		       inet_addr(prefer ? "93.184.216.35" : "93.184.216.34"));
		assert(((struct sockaddr_in *)res->ai_next->ai_addr)->sin_addr.s_addr ==
		       inet_addr(prefer ? "93.184.216.34" : "93.184.216.35"));
		freeaddrinfo(res);
	}
	assert(!unlink(hint));
	test_steam_content_dns(steam, &server, bind_sa);
	assert(!sendto(srv, "", 0, 0, (struct sockaddr *)&bind_sa, sizeof(bind_sa)));
	pthread_join(tid, NULL);
	close(srv);
	unsetenv("LUNET_VFS_DNS_PORT");
	puts("PASS test_vfs_dns");
}

static void test_af_unix_long_and_symlinks(void)
{
	/* Create nested dir so guest path fits in 108 bytes (~98 bytes) while translated host path
	 * exceeds 108 bytes (>115 bytes), exercising O_PATH /proc/self/fd/<dirfd>/<base> fallback. */
	const char *long_dir =
		"/run/lunet/aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
	assert(mkdir(long_dir, 0755) == 0);
	char long_sock[108];
	int wn = snprintf(long_sock, sizeof(long_sock), "%s/s.sock", long_dir);
	assert(wn > 80 && wn < (int)sizeof(long_sock));

	int srv = socket(AF_UNIX, SOCK_STREAM, 0);
	assert(srv >= 0);
	struct sockaddr_un sa = {0};
	sa.sun_family = AF_UNIX;
	strcpy(sa.sun_path, long_sock);
	assert(bind(srv, (struct sockaddr *)&sa, sizeof(sa)) == 0);
	assert(listen(srv, 4) == 0);

	/* getsockname returns the original guest path, not /proc/self/fd/... */
	struct sockaddr_un gs = {0};
	socklen_t gsl = sizeof(gs);
	assert(getsockname(srv, (struct sockaddr *)&gs, &gsl) == 0);
	assert(gs.sun_family == AF_UNIX);
	assert(strcmp(gs.sun_path, long_sock) == 0);
	assert(gsl == (socklen_t)(offsetof(struct sockaddr_un, sun_path) + strlen(long_sock) + 1));

	/* getsockname addrlen truncation semantics */
	struct sockaddr_un trunc_sa;
	memset(&trunc_sa, 0xAA, sizeof(trunc_sa));
	socklen_t trunc_len = (socklen_t)(offsetof(struct sockaddr_un, sun_path) + 10);
	assert(getsockname(srv, (struct sockaddr *)&trunc_sa, &trunc_len) == 0);
	assert(trunc_len == (socklen_t)(offsetof(struct sockaddr_un, sun_path) + strlen(long_sock) + 1));
	assert(memcmp(trunc_sa.sun_path, long_sock, 10) == 0);
	assert((unsigned char)trunc_sa.sun_path[10] == 0xAA);

	/* Direct connect + getpeername + accept4 */
	int cli = socket(AF_UNIX, SOCK_STREAM, 0);
	assert(cli >= 0);
	assert(connect(cli, (struct sockaddr *)&sa, sizeof(sa)) == 0);
	struct sockaddr_un peer = {0};
	socklen_t plen = sizeof(peer);
	assert(getpeername(cli, (struct sockaddr *)&peer, &plen) == 0);
	assert(peer.sun_family == AF_UNIX && strcmp(peer.sun_path, long_sock) == 0);
	int acc = accept4(srv, NULL, NULL, SOCK_CLOEXEC);
	assert(acc >= 0);
	close(acc);
	close(cli);

	/* Symlinked AF_UNIX connect (Chromium SingletonSocket pattern) */
	assert(symlink(long_sock, "/run/lunet/singleton-sock-link") == 0);
	int cli2 = socket(AF_UNIX, SOCK_STREAM, 0);
	assert(cli2 >= 0);
	struct sockaddr_un lsa = {0};
	lsa.sun_family = AF_UNIX;
	strcpy(lsa.sun_path, "/run/lunet/singleton-sock-link");
	assert(connect(cli2, (struct sockaddr *)&lsa, sizeof(lsa)) == 0);
	memset(&peer, 0, sizeof(peer));
	plen = sizeof(peer);
	assert(getpeername(cli2, (struct sockaddr *)&peer, &plen) == 0);
	assert(strcmp(peer.sun_path, long_sock) == 0);
	int acc2 = accept(srv, NULL, NULL);
	assert(acc2 >= 0);
	close(acc2);
	close(cli2);
	close(srv);
	assert(unlink("/run/lunet/singleton-sock-link") == 0);
	assert(unlink(long_sock) == 0);
	assert(rmdir(long_dir) == 0);

	/* AF_UNIX SOCK_DGRAM sendto/recvfrom + sendmsg/recvmsg with symlink & reverse path translation */
	int dga = socket(AF_UNIX, SOCK_DGRAM, 0);
	int dgb = socket(AF_UNIX, SOCK_DGRAM, 0);
	assert(dga >= 0 && dgb >= 0);
	struct sockaddr_un ua = {0}, ub = {0}, ulink = {0};
	ua.sun_family = AF_UNIX;
	strcpy(ua.sun_path, "/run/lunet/dg-a.sock");
	ub.sun_family = AF_UNIX;
	strcpy(ub.sun_path, "/run/lunet/dg-b.sock");
	assert(bind(dga, (struct sockaddr *)&ua, sizeof(ua)) == 0);
	assert(bind(dgb, (struct sockaddr *)&ub, sizeof(ub)) == 0);
	assert(symlink("/run/lunet/dg-b.sock", "/run/lunet/dg-b-link") == 0);
	ulink.sun_family = AF_UNIX;
	strcpy(ulink.sun_path, "/run/lunet/dg-b-link");

	assert(sendto(dga, "ping", 4, 0, (struct sockaddr *)&ulink, sizeof(ulink)) == 4);
	char rbuf[16] = {0};
	struct sockaddr_un rsrc = {0};
	socklen_t rslen = sizeof(rsrc);
	assert(recvfrom(dgb, rbuf, sizeof(rbuf), 0, (struct sockaddr *)&rsrc, &rslen) == 4);
	assert(memcmp(rbuf, "ping", 4) == 0);
	assert(rsrc.sun_family == AF_UNIX && strcmp(rsrc.sun_path, "/run/lunet/dg-a.sock") == 0);

	char reply[] = "pong";
	struct iovec siov = { .iov_base = reply, .iov_len = 4 };
	struct msghdr smsg;
	memset(&smsg, 0, sizeof(smsg));
	smsg.msg_name = &ua;
	smsg.msg_namelen = sizeof(ua);
	smsg.msg_iov = &siov;
	smsg.msg_iovlen = 1;
	assert(sendmsg(dgb, &smsg, 0) == 4);

	char mrbuf[16] = {0};
	struct sockaddr_un mrsrc = {0};
	struct iovec riov = { .iov_base = mrbuf, .iov_len = sizeof(mrbuf) };
	struct msghdr rmsg;
	memset(&rmsg, 0, sizeof(rmsg));
	rmsg.msg_name = &mrsrc;
	rmsg.msg_namelen = sizeof(mrsrc);
	rmsg.msg_iov = &riov;
	rmsg.msg_iovlen = 1;
	assert(recvmsg(dga, &rmsg, 0) == 4);
	assert(memcmp(mrbuf, "pong", 4) == 0);
	assert(mrsrc.sun_family == AF_UNIX && strcmp(mrsrc.sun_path, "/run/lunet/dg-b.sock") == 0);

	close(dga);
	close(dgb);
	assert(unlink("/run/lunet/dg-b-link") == 0);
	assert(unlink("/run/lunet/dg-a.sock") == 0);
	assert(unlink("/run/lunet/dg-b.sock") == 0);

	puts("PASS test_af_unix_long_and_symlinks");
}

static void test_posix_and_nss(void)
{
	/* mkfifo, mkfifoat, mknod */
	assert(mkfifo("/run/lunet/test.fifo", 0644) == 0);
	struct stat st;
	assert(stat("/run/lunet/test.fifo", &st) == 0 && S_ISFIFO(st.st_mode));
	int dfd = open("/run/lunet", O_RDONLY | O_DIRECTORY);
	assert(dfd >= 0);
	assert(mkfifoat(dfd, "test2.fifo", 0644) == 0);
	assert(stat("/run/lunet/test2.fifo", &st) == 0 && S_ISFIFO(st.st_mode));
	close(dfd);
	assert(mknod("/run/lunet/test3.fifo", S_IFIFO | 0644, 0) == 0);
	assert(stat("/run/lunet/test3.fifo", &st) == 0 && S_ISFIFO(st.st_mode));
	assert(unlink("/run/lunet/test.fifo") == 0);
	assert(unlink("/run/lunet/test2.fifo") == 0);
	assert(unlink("/run/lunet/test3.fifo") == 0);

	/* utime, utimes, lutimes */
	int tfd = open("/run/lunet/time-target.txt", O_WRONLY | O_CREAT | O_TRUNC, 0644);
	assert(tfd >= 0);
	close(tfd);
	struct utimbuf utb = { .actime = 1700000000, .modtime = 1700000100 };
	assert(utime("/run/lunet/time-target.txt", &utb) == 0);
	assert(stat("/run/lunet/time-target.txt", &st) == 0 && st.st_mtime == 1700000100);
	struct timeval tvs[2] = { { 1700000200, 0 }, { 1700000300, 0 } };
	assert(utimes("/run/lunet/time-target.txt", tvs) == 0);
	assert(stat("/run/lunet/time-target.txt", &st) == 0 && st.st_mtime == 1700000300);
	assert(symlink("/run/lunet/time-target.txt", "/run/lunet/time-link") == 0);
	struct timeval ltvs[2] = { { 1700000400, 0 }, { 1700000500, 0 } };
	assert(lutimes("/run/lunet/time-link", ltvs) == 0);
	assert(stat("/run/lunet/time-target.txt", &st) == 0 && st.st_mtime == 1700000300);
	assert(unlink("/run/lunet/time-link") == 0);
	assert(unlink("/run/lunet/time-target.txt") == 0);

	/* inotify_add_watch */
	assert(mkdir("/run/lunet/inotify-dir", 0755) == 0);
	int ifd = inotify_init1(IN_NONBLOCK | IN_CLOEXEC);
	assert(ifd >= 0);
	int wd = inotify_add_watch(ifd, "/run/lunet/inotify-dir", IN_CREATE);
	assert(wd >= 0);
	int cfd = open("/run/lunet/inotify-dir/watched.txt", O_WRONLY | O_CREAT | O_TRUNC, 0644);
	assert(cfd >= 0);
	close(cfd);
	char ibuf[512] __attribute__((aligned(__alignof__(struct inotify_event))));
	ssize_t in = read(ifd, ibuf, sizeof(ibuf));
	assert(in >= (ssize_t)sizeof(struct inotify_event));
	struct inotify_event *ev = (struct inotify_event *)ibuf;
	assert(ev->wd == wd && (ev->mask & IN_CREATE) && strcmp(ev->name, "watched.txt") == 0);
	close(ifd);
	assert(unlink("/run/lunet/inotify-dir/watched.txt") == 0);
	assert(rmdir("/run/lunet/inotify-dir") == 0);

	/* VFS /etc/passwd: getpwuid / getpwnam / getpwuid_r / getpwnam_r */
	struct passwd *pw = getpwuid(1337);
	assert(pw != NULL);
	assert(strcmp(pw->pw_name, "lunetuser") == 0);
	assert(pw->pw_uid == 1337 && pw->pw_gid == 1337);
	assert(strcmp(pw->pw_dir, "/home/lunetuser") == 0);
	assert(strcmp(pw->pw_shell, "/bin/sh") == 0);

	pw = getpwnam("lunetuser");
	assert(pw != NULL && pw->pw_uid == 1337);

	struct passwd pwd_r;
	struct passwd *pwd_res = NULL;
	char small_buf[8];
	assert(getpwuid_r(1337, &pwd_r, small_buf, sizeof(small_buf), &pwd_res) == ERANGE);
	assert(pwd_res == NULL);
	char pw_buf[256];
	assert(getpwnam_r("lunetuser", &pwd_r, pw_buf, sizeof(pw_buf), &pwd_res) == 0);
	assert(pwd_res == &pwd_r && pwd_r.pw_uid == 1337);
	assert(getpwnam_r("no-such-user", &pwd_r, pw_buf, sizeof(pw_buf), &pwd_res) == 0);
	assert(pwd_res == NULL);

	/* VFS /etc/group: getgrgid / getgrnam / getgrgid_r / getgrnam_r */
	struct group *gr = getgrgid(2468);
	assert(gr != NULL);
	assert(strcmp(gr->gr_name, "lunetgrp") == 0 && gr->gr_gid == 2468);
	assert(gr->gr_mem != NULL && gr->gr_mem[0] != NULL && strcmp(gr->gr_mem[0], "lunetuser") == 0);
	assert(gr->gr_mem[1] != NULL && strcmp(gr->gr_mem[1], "gamer") == 0);
	assert(gr->gr_mem[2] != NULL && strcmp(gr->gr_mem[2], "guest") == 0);
	assert(gr->gr_mem[3] == NULL);

	gr = getgrnam("lunetgrp");
	assert(gr != NULL && gr->gr_gid == 2468);

	struct group grp_r;
	struct group *grp_res = NULL;
	assert(getgrnam_r("lunetgrp", &grp_r, small_buf, sizeof(small_buf), &grp_res) == ERANGE);
	assert(grp_res == NULL);
	char gr_buf[512];
	assert(getgrgid_r(2468, &grp_r, gr_buf, sizeof(gr_buf), &grp_res) == 0);
	assert(grp_res == &grp_r && strcmp(grp_r.gr_name, "lunetgrp") == 0);
	assert(getgrgid_r(99999, &grp_r, gr_buf, sizeof(gr_buf), &grp_res) == 0);
	assert(grp_res == NULL);

	puts("PASS test_posix_and_nss");
}

static void spawn_and_check_other_pid_exe(char *const child_argv[], char *const child_envp[],
					  const char *expected_exe)
{
	int ready_pipe[2], hold_pipe[2];
	assert(pipe(ready_pipe) == 0);
	assert(pipe(hold_pipe) == 0);
	pid_t pid = fork();
	assert(pid >= 0);
	if (pid == 0) {
		close(ready_pipe[0]);
		close(hold_pipe[1]);
		dup2(hold_pipe[0], STDIN_FILENO);
		dup2(ready_pipe[1], STDOUT_FILENO);
		close(hold_pipe[0]);
		close(ready_pipe[1]);
		syscall(__NR_execve, g_self_host_bin, child_argv, child_envp);
		_exit(127);
	}
	close(ready_pipe[1]);
	close(hold_pipe[0]);
	char rdy = 0;
	assert(read(ready_pipe[0], &rdy, 1) == 1 && rdy == 'R');
	close(ready_pipe[0]);

	char proc_exe[64], proc_dir[64], linkbuf[512];
	snprintf(proc_exe, sizeof(proc_exe), "/proc/%d/exe", (int)pid);
	snprintf(proc_dir, sizeof(proc_dir), "/proc/%d", (int)pid);

	ssize_t n = readlink(proc_exe, linkbuf, sizeof(linkbuf) - 1);
	assert(n > 0);
	linkbuf[n] = '\0';
	assert(strcmp(linkbuf, expected_exe) == 0);

	int dfd = open(proc_dir, O_RDONLY | O_DIRECTORY);
	assert(dfd >= 0);
	n = readlinkat(dfd, "exe", linkbuf, sizeof(linkbuf) - 1);
	assert(n > 0);
	linkbuf[n] = '\0';
	assert(strcmp(linkbuf, expected_exe) == 0);
	close(dfd);

	char *rp = realpath(proc_exe, NULL);
	assert(rp != NULL && strcmp(rp, expected_exe) == 0);
	free(rp);

	close(hold_pipe[1]);
	int st = 0;
	assert(waitpid(pid, &st, 0) == pid && WIFEXITED(st) && WEXITSTATUS(st) == 0);
}

static void test_proc_exe_and_comm(void)
{
	/* 1. prctl(PR_GET_NAME) reflects basename(LUNET_VFS_SELF_EXE) */
	char comm[16] = {0};
	assert(prctl(PR_GET_NAME, comm, 0, 0, 0) == 0);
	assert(strcmp(comm, "lunet-test-app") == 0);

	/* 2. /proc/self/exe, /proc/thread-self/exe, /proc/<self_pid>/exe, and readlinkat(dirfd, "exe") */
	char linkbuf[512];
	memset(linkbuf, '#', sizeof(linkbuf));
	ssize_t n = readlink("/proc/self/exe", linkbuf, sizeof(linkbuf) - 1);
	assert(n > 0);
	assert(linkbuf[n] == '#');
	linkbuf[n] = '\0';
	assert(strcmp(linkbuf, "/usr/bin/lunet-test-app") == 0);

	n = readlink("/proc/thread-self/exe", linkbuf, sizeof(linkbuf) - 1);
	assert(n > 0);
	linkbuf[n] = '\0';
	assert(strcmp(linkbuf, "/usr/bin/lunet-test-app") == 0);

	char self_pid_exe[64];
	snprintf(self_pid_exe, sizeof(self_pid_exe), "/proc/%d/exe", (int)getpid());
	n = readlink(self_pid_exe, linkbuf, sizeof(linkbuf) - 1);
	assert(n > 0);
	linkbuf[n] = '\0';
	assert(strcmp(linkbuf, "/usr/bin/lunet-test-app") == 0);

	int pfd = open("/proc/self", O_RDONLY | O_DIRECTORY);
	assert(pfd >= 0);
	n = readlinkat(pfd, "exe", linkbuf, sizeof(linkbuf) - 1);
	assert(n > 0);
	linkbuf[n] = '\0';
	assert(strcmp(linkbuf, "/usr/bin/lunet-test-app") == 0);
	close(pfd);

	char *rp = realpath("/proc/thread-self/exe", NULL);
	assert(rp != NULL && strcmp(rp, "/usr/bin/lunet-test-app") == 0);
	free(rp);

	/* 3. /proc/<other_pid>/exe via /proc/<pid>/environ LUNET_VFS_SELF_EXE */
	char *argv_env[] = { "child-env", "--sleep-child", NULL };
	char *env_with_self[] = { "LUNET_VFS_SELF_EXE=/opt/steam/steam", NULL };
	spawn_and_check_other_pid_exe(argv_env, env_with_self, "/opt/steam/steam");

	/* 4. /proc/<other_pid>/exe fallback via /proc/<pid>/cmdline after ld-linux-aarch64.so.1 */
	const char *host_rootfs = getenv("TEST_HOST_ROOTFS");
	assert(host_rootfs != NULL && host_rootfs[0] == '/');
	char host_target[512];
	snprintf(host_target, sizeof(host_target), "%s/usr/bin/steamwebhelper", host_rootfs);
	char *argv_cmd[] = {
		"/fake/ld-linux-aarch64.so.1",
		"--library-path", "/tmp/libs",
		"--argv0", "steamwebhelper",
		host_target,
		"--sleep-child",
		NULL
	};
	char *env_empty[] = { NULL };
	spawn_and_check_other_pid_exe(argv_cmd, env_empty, "/usr/bin/steamwebhelper");

	puts("PASS test_proc_exe_and_comm");
}

static void test_cpu_affinity_and_topology(void)
{
	/* Verify LUNET_VFS_CPU_MASK pins sched_getaffinity, clamps sched_setaffinity, and
	 * virtualizes sysconf(_SC_NPROCESSORS_ONLN) + /sys/devices/system/cpu/{online,present}. */
	pid_t pid = fork();
	assert(pid >= 0);
	if (pid == 0) {
		setenv("LUNET_VFS_CPU_MASK", "0x1", 1);
		char *argv[] = { g_self_host_bin, "--cpu-mask-child", NULL };
		syscall(__NR_execve, g_self_host_bin, argv, environ);
		_exit(127);
	}
	int st = 0;
	assert(waitpid(pid, &st, 0) == pid && WIFEXITED(st) && WEXITSTATUS(st) == 0);
	puts("PASS test_cpu_affinity_and_topology");
}

static void test_flock_readonly_shared(void)
{
	int fd = open("/etc/lunet-test.txt", O_RDONLY);
	assert(fd >= 0);
	assert(flock(fd, LOCK_SH | LOCK_NB) == 0);
	assert(flock(fd, LOCK_UN) == 0);
	close(fd);
	puts("PASS test_flock_readonly_shared");
}

static void test_memguard_pageout_and_willneed(void)
{
	int rdy_pipe[2], done_pipe[2];
	assert(pipe(rdy_pipe) == 0);
	assert(pipe(done_pipe) == 0);
	pid_t pid = fork();
	assert(pid >= 0);
	if (pid == 0) {
		close(rdy_pipe[0]);
		close(done_pipe[1]);
		setenv("LUNET_MEMGUARD_FORCE", "1", 1);
		char rfd[16], dfd[16];
		snprintf(rfd, sizeof(rfd), "%d", rdy_pipe[1]);
		snprintf(dfd, sizeof(dfd), "%d", done_pipe[0]);
		char *argv[] = { g_self_host_bin, "--memguard-child", rfd, dfd, NULL };
		syscall(__NR_execve, g_self_host_bin, argv, environ);
		_exit(127);
	}
	close(rdy_pipe[1]);
	close(done_pipe[0]);
	char ch = 0;
	assert(read(rdy_pipe[0], &ch, 1) == 1 && ch == 'R');
	close(rdy_pipe[0]);

	char cmd_path[128], ack_path[128], ack[128];
	snprintf(cmd_path, sizeof(cmd_path), "/run/lunet/memguard.%d.cmd", (int)pid);
	snprintf(ack_path, sizeof(ack_path), "/run/lunet/memguard.%d.ack", (int)pid);
	unlink(ack_path);

	int fd = open(cmd_path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
	assert(fd >= 0);
	assert(write(fd, "pageout 32768\n", 14) == 14);
	close(fd);
	assert(kill(pid, 62) == 0);

	int got = 0;
	for (int i = 0; i < 100; i++) {
		int afd = open(ack_path, O_RDONLY);
		if (afd >= 0) {
			ssize_t n = read(afd, ack, sizeof(ack) - 1);
			close(afd);
			if (n > 0) {
				ack[n] = '\0';
				got = 1;
				break;
			}
		}
		usleep(10000);
	}
	assert(got == 1);
	assert(strncmp(ack, "ok pageout ", 11) == 0);
	unsigned long kb = strtoul(ack + 11, NULL, 10);
	assert(kb >= 8192);
	unlink(ack_path);

	/* Now exercise willneed restore and verify child data integrity. */
	fd = open(cmd_path, O_WRONLY | O_CREAT | O_TRUNC, 0644);
	assert(fd >= 0);
	assert(write(fd, "willneed 32768\n", 15) == 15);
	close(fd);
	assert(kill(pid, 62) == 0);

	got = 0;
	for (int i = 0; i < 100; i++) {
		int afd = open(ack_path, O_RDONLY);
		if (afd >= 0) {
			ssize_t n = read(afd, ack, sizeof(ack) - 1);
			close(afd);
			if (n > 0) {
				ack[n] = '\0';
				got = 1;
				break;
			}
		}
		usleep(10000);
	}
	assert(got == 1);
	assert(strncmp(ack, "ok willneed ", 12) == 0);
	unlink(ack_path);

	assert(write(done_pipe[1], "G", 1) == 1);
	close(done_pipe[1]);
	int st = 0;
	assert(waitpid(pid, &st, 0) == pid && WIFEXITED(st) && WEXITSTATUS(st) == 0);
	puts("PASS test_memguard_pageout_and_willneed");
}

static void test_network_manager(int steam)
{
	void *lib = dlopen("libnm.so.0", RTLD_LAZY | RTLD_LOCAL);
	assert(lib);
	void *(*finish)(void *, void **) = dlsym(RTLD_DEFAULT, "nm_client_new_finish");
	assert(finish);
	void *error = NULL;
	int running = 1, absent = 0;
	assert(finish(&running, &error) == &running && running == 1 && !error);
	assert(finish(&absent, &error) == (steam ? NULL : &absent));
	if (steam) {
		assert(absent == -1 && error && !strcmp(error, "no manager"));
		absent = 0;
		assert(!finish(&absent, NULL) && absent == -1);
	} else {
		assert(absent == 0 && !error);
	}
	error = NULL;
	assert(!finish(NULL, &error) && error && !strcmp(error, "init failed"));
	dlclose(lib);
	puts(steam ? "PASS test_network_manager_steam" : "PASS test_network_manager_passthrough");
}

static void check_loopback(int expect_link)
{
	unsigned int lo = if_nametoindex("lo");
	assert(lo);
	struct if_nameindex *names = if_nameindex();
	assert(names);
	int found = 0;
	struct if_nameindex *n;
	for (n = names; n->if_index; n++) {
		assert(n->if_name && n->if_name[0]);
		if (n->if_index == lo) {
			assert(!strcmp(n->if_name, "lo"));
			found++;
		}
	}
	assert(!n->if_name && found == 1);
	if_freenameindex(names);

	struct ifaddrs *addrs = NULL;
	assert(getifaddrs(&addrs) == 0);
	int found_link = 0;
	found = 0;
	for (struct ifaddrs *a = addrs; a; a = a->ifa_next) {
		if (!a->ifa_addr || strcmp(a->ifa_name, "lo"))
			continue;
		if (a->ifa_addr->sa_family == AF_PACKET)
			found_link = 1;
		if (a->ifa_addr->sa_family != AF_INET)
			continue;
		assert(a->ifa_flags & IFF_LOOPBACK);
		assert(a->ifa_netmask && a->ifa_netmask->sa_family == AF_INET);
		if (((struct sockaddr_in *)a->ifa_addr)->sin_addr.s_addr == htonl(INADDR_LOOPBACK))
			found++;
	}
	assert(found);
	/* An unrestricted glibc query includes link-layer data that an
	 * unconditional IPv4 fallback would lose. */
	assert(!expect_link || found_link);
	freeifaddrs(addrs);
}

/* Restrict only this child. The real glibc requests must fail before the
 * adapter is allowed to use another view of the same kernel interfaces. */
static void check_restricted_interfaces(int error, int expect_fallback)
{
	pid_t child = fork();
	assert(child >= 0);
	if (!child) {
		struct sock_filter filter[] = {
			BPF_STMT(BPF_LD | BPF_W | BPF_ABS, offsetof(struct seccomp_data, nr)),
			BPF_JUMP(BPF_JMP | BPF_JEQ | BPF_K, SYS_bind, 0, 1),
			BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ERRNO | error),
			BPF_STMT(BPF_RET | BPF_K, SECCOMP_RET_ALLOW),
		};
		struct sock_fprog prog = { .len = sizeof(filter) / sizeof(*filter), .filter = filter };
		assert(!prctl(PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0));
		assert(!prctl(PR_SET_SECCOMP, SECCOMP_MODE_FILTER, &prog));
		void *libc = dlopen("libc.so.6", RTLD_NOW);
		assert(libc);
		struct if_nameindex *(*native)(void) = dlsym(libc, "if_nameindex");
		assert(native && !native() && errno == error);
		int (*native_addrs)(struct ifaddrs **) = dlsym(libc, "getifaddrs");
		struct ifaddrs *addrs = NULL;
		assert(native_addrs && native_addrs(&addrs) == -1 && errno == error);
		if (expect_fallback) {
			check_loopback(0);
			check_loopback(0);
		} else {
			assert(!if_nameindex() && errno == error);
			assert(getifaddrs(&addrs) == -1 && errno == error);
		}
		_exit(0);
	}
	int status;
	assert(waitpid(child, &status, 0) == child && WIFEXITED(status) && WEXITSTATUS(status) == 0);
}

static void test_interface_discovery(int enabled)
{
	check_loopback(1);
	check_restricted_interfaces(EACCES, enabled);
	check_restricted_interfaces(EPERM, enabled);
	check_restricted_interfaces(EIO, 0);
}

int main(int argc, char **argv)
{
	if (argc == 2 && !strcmp(argv[1], "--lookup-stats")) {
		struct stat st;
		assert(stat("/etc/lunet-test.txt", &st) == 0 && S_ISREG(st.st_mode));
		assert(stat("/etc/link-abs", &st) == 0 && S_ISREG(st.st_mode));
		assert(stat("/opt/stats/marker.txt", &st) == 0 && S_ISREG(st.st_mode));
		return 0;
	}
	if (argc == 2 && !strcmp(argv[1], "--steam-wrapper")) {
		const char *exe = "/opt/steam/linuxarm64/steam-launch-wrapper";
		char buf[128];
		memset(buf, '#', sizeof(buf));
		buf[sizeof(buf) - 1] = '\0';
		ssize_t n = readlink("/proc/self/exe", buf, sizeof(buf));
		assert(n == (ssize_t)strlen(exe) && !strcmp(buf, exe));
		memset(buf, '#', sizeof(buf));
		assert(readlink("/proc/self/exe", buf, n) == n && buf[n] == '#');
		memset(buf, '#', sizeof(buf));
		assert(readlink("/proc/self/exe", buf, 4) == 4 && buf[4] == '#');
		puts("PASS test_steam_wrapper_self_path");
		return 0;
	}
	if (argc == 4 && !strcmp(argv[1], "--proton-child")) {
		const char *topology = getenv("WINE_CPU_TOPOLOGY");
		const char *timelines = getenv("LUNET_DXVK_HOST_TIMELINES");
		assert(topology && !strcmp(topology, argv[2]));
		assert(!strcmp(timelines ? timelines : "0", argv[3]));
		return 0;
	}
	if (argc == 2 && !strcmp(argv[1], "--interfaces-disabled")) {
		test_interface_discovery(0);
		puts("PASS test_interface_passthrough");
		return 0;
	}
	if (argc == 2 && !strcmp(argv[1], "--interfaces-only")) {
		test_interface_discovery(1);
		puts("PASS test_interface_standalone");
		return 0;
	}
	if (argc == 3 && !strcmp(argv[1], "--nm")) {
		test_network_manager(!strcmp(argv[2], "steam"));
		if (!strcmp(argv[2], "steam"))
			test_vfs_dns(1);
		return 0;
	}
	if (argc >= 2 && strcmp(argv[argc - 1], "--cpu-mask-child") == 0) {
		cpu_set_t set;
		CPU_ZERO(&set);
		assert(sched_getaffinity(0, sizeof(set), &set) == 0);
		assert(CPU_COUNT(&set) == 1 && CPU_ISSET(0, &set));
		assert(sysconf(_SC_NPROCESSORS_ONLN) == 1);
		assert(sysconf(_SC_NPROCESSORS_CONF) == 1);

		char buf[32] = {0};
		int fd = open("/sys/devices/system/cpu/online", O_RDONLY);
		assert(fd >= 0);
		ssize_t n = read(fd, buf, sizeof(buf) - 1);
		close(fd);
		assert(n > 0 && strcmp(buf, "0\n") == 0);

		FILE *fp = fopen("/sys/devices/system/cpu/present", "r");
		assert(fp != NULL);
		memset(buf, 0, sizeof(buf));
		assert(fgets(buf, sizeof(buf), fp) != NULL && strcmp(buf, "0\n") == 0);
		fclose(fp);

		/* Attempting to widen affinity back to CPU 1 must clamp to pinned mask {0}. */
		cpu_set_t wide;
		CPU_ZERO(&wide);
		CPU_SET(0, &wide);
		CPU_SET(1, &wide);
		assert(sched_setaffinity(0, sizeof(wide), &wide) == 0);
		CPU_ZERO(&set);
		assert(sched_getaffinity(0, sizeof(set), &set) == 0);
		assert(CPU_COUNT(&set) == 1 && CPU_ISSET(0, &set));
		return 0;
	}

	if (argc >= 4 && strcmp(argv[1], "--memguard-child") == 0) {
		int rfd = atoi(argv[2]);
		int dfd = atoi(argv[3]);
		size_t sz = 8U * 1024U * 1024U;
		unsigned char *buf = mmap(NULL, sz, PROT_READ | PROT_WRITE,
					  MAP_PRIVATE | MAP_ANONYMOUS, -1, 0);
		assert(buf != MAP_FAILED);
		for (size_t i = 0; i < sz; i += 4096U)
			buf[i] = (unsigned char)((i >> 12) ^ 0x5A);
		char ch = 'R';
		assert(write(rfd, &ch, 1) == 1);
		close(rfd);
		/* Wait for parent to finish pageout + willneed signals (handle EINTR cleanly). */
		ssize_t rn;
		do {
			rn = read(dfd, &ch, 1);
		} while (rn < 0 && errno == EINTR);
		assert(rn == 1 && ch == 'G');
		close(dfd);
		for (size_t i = 0; i < sz; i += 4096U)
			assert(buf[i] == (unsigned char)((i >> 12) ^ 0x5A));
		munmap(buf, sz);
		return 0;
	}

	if (argc >= 2 && strcmp(argv[argc - 1], "--sleep-child") == 0) {
		char ch = 'R';
		if (write(STDOUT_FILENO, &ch, 1) != 1)
			_exit(1);
		while (read(STDIN_FILENO, &ch, 1) > 0) {}
		_exit(0);
	}

	if (argv[0][0] == '/') {
		snprintf(g_self_host_bin, sizeof(g_self_host_bin), "%s", argv[0]);
	} else {
		char raw_cwd[512] = {0};
		assert(syscall(__NR_getcwd, raw_cwd, sizeof(raw_cwd)) > 0);
		snprintf(g_self_host_bin, sizeof(g_self_host_bin), "%s/%s", raw_cwd, argv[0]);
	}

	test_lookup_changes();
	test_metadata_flags();
	test_metadata_cycle();
	test_metadata_exchange();
	test_basic_vfs();
	test_af_unix_long_and_symlinks();
	test_posix_and_nss();
	test_proc_exe_and_comm();
	test_sysvipc_and_posix_shm();
	test_vfs_dns(0);
	test_interface_discovery(1);
	puts("PASS test_interface_discovery");
	test_seccomp_sigsys_survival();
	test_cpu_affinity_and_topology();
	test_flock_readonly_shared();
	test_memguard_pageout_and_willneed();
	puts("ALL LUNET VFS TESTS PASSED");
	return 0;
}
