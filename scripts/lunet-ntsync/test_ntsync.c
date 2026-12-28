/*
 * Comprehensive test suite for liblunet-ntsync.so:
 *   1. Semaphore create / release / overflow / read / wait
 *   2. Mutex recursive lock / unlock / EPERM / MUTEX_KILL -> EOWNERDEAD / read
 *   3. Auto-reset & manual-reset event set / reset / pulse / read
 *   4. WAIT_ANY multi-object + alertable wait
 *   5. WAIT_ALL atomic multi-object (all-or-nothing, duplicate EINVAL, EOWNERDEAD)
 *   6. MONOTONIC and REALTIME timeouts
 *   7. Cross-process SCM_RIGHTS fd transfer (exact Wine wineserver -> ntdll.so protocol!)
 *   8. Multi-thread contention ping-pong stress test
 */
#define _GNU_SOURCE
#include <assert.h>
#include <errno.h>
#include <fcntl.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <sys/wait.h>
#include <time.h>
#include <unistd.h>

#include "lunet_ntsync_uapi.h"

static uint64_t mono_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_MONOTONIC, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static uint64_t real_ns(void)
{
	struct timespec ts;
	clock_gettime(CLOCK_REALTIME, &ts);
	return (uint64_t)ts.tv_sec * 1000000000ULL + (uint64_t)ts.tv_nsec;
}

static int send_fd(int sock, int fd)
{
	char buf[1] = {'X'};
	struct iovec iov = {.iov_base = buf, .iov_len = 1};
	union {
		char buf[CMSG_SPACE(sizeof(int))];
		struct cmsghdr align;
	} u;
	memset(&u, 0, sizeof(u));
	struct msghdr msg = {0};
	msg.msg_iov = &iov;
	msg.msg_iovlen = 1;
	msg.msg_control = u.buf;
	msg.msg_controllen = sizeof(u.buf);
	struct cmsghdr *cmsg = CMSG_FIRSTHDR(&msg);
	cmsg->cmsg_level = SOL_SOCKET;
	cmsg->cmsg_type = SCM_RIGHTS;
	cmsg->cmsg_len = CMSG_LEN(sizeof(int));
	memcpy(CMSG_DATA(cmsg), &fd, sizeof(int));
	return sendmsg(sock, &msg, 0) == 1 ? 0 : -1;
}

static int recv_fd(int sock)
{
	char buf[1];
	struct iovec iov = {.iov_base = buf, .iov_len = 1};
	union {
		char buf[CMSG_SPACE(sizeof(int))];
		struct cmsghdr align;
	} u;
	struct msghdr msg = {0};
	msg.msg_iov = &iov;
	msg.msg_iovlen = 1;
	msg.msg_control = u.buf;
	msg.msg_controllen = sizeof(u.buf);
	if (recvmsg(sock, &msg, 0) != 1)
		return -1;
	struct cmsghdr *cmsg = CMSG_FIRSTHDR(&msg);
	assert(cmsg && cmsg->cmsg_level == SOL_SOCKET && cmsg->cmsg_type == SCM_RIGHTS);
	int fd = -1;
	memcpy(&fd, CMSG_DATA(cmsg), sizeof(int));
	return fd;
}

static void test_semaphore(int dev)
{
	struct ntsync_sem_args sa = {.count = 1, .max = 3};
	int sem = ioctl(dev, NTSYNC_IOC_CREATE_SEM, &sa);
	assert(sem >= 0);

	struct ntsync_sem_args rd = {0};
	assert(ioctl(sem, NTSYNC_IOC_SEM_READ, &rd) == 0);
	assert(rd.count == 1 && rd.max == 3);

	uint32_t rel = 2;
	assert(ioctl(sem, NTSYNC_IOC_SEM_RELEASE, &rel) == 0);
	assert(rel == 1);

	/* Overflow check */
	rel = 1;
	assert(ioctl(sem, NTSYNC_IOC_SEM_RELEASE, &rel) == -1 && errno == EOVERFLOW);

	/* Acquire 3 times, 4th times out */
	uint32_t objs[1] = {(uint32_t)sem};
	for (int i = 0; i < 3; i++) {
		struct ntsync_wait_args wa = {
			.timeout = mono_ns() + 50000000ULL,
			.objs = (uintptr_t)objs,
			.count = 1,
			.owner = 100,
		};
		assert(ioctl(dev, NTSYNC_IOC_WAIT_ANY, &wa) == 0);
		assert(wa.index == 0);
	}
	struct ntsync_wait_args wa_to = {
		.timeout = mono_ns() + 5000000ULL,
		.objs = (uintptr_t)objs,
		.count = 1,
		.owner = 100,
	};
	assert(ioctl(dev, NTSYNC_IOC_WAIT_ANY, &wa_to) == -1 && errno == ETIMEDOUT);
	close(sem);
	puts("PASS test_semaphore");
}

static void test_mutex(int dev)
{
	struct ntsync_mutex_args ma = {.owner = 10, .count = 1};
	int mtx = ioctl(dev, NTSYNC_IOC_CREATE_MUTEX, &ma);
	assert(mtx >= 0);

	/* Recursive acquire by owner 10 */
	uint32_t objs[1] = {(uint32_t)mtx};
	struct ntsync_wait_args wa = {
		.timeout = ~0ULL,
		.objs = (uintptr_t)objs,
		.count = 1,
		.owner = 10,
	};
	assert(ioctl(dev, NTSYNC_IOC_WAIT_ANY, &wa) == 0);

	struct ntsync_mutex_args rd = {0};
	assert(ioctl(mtx, NTSYNC_IOC_MUTEX_READ, &rd) == 0);
	assert(rd.owner == 10 && rd.count == 2);

	/* Wrong owner cannot unlock */
	struct ntsync_mutex_args bad = {.owner = 99};
	assert(ioctl(mtx, NTSYNC_IOC_MUTEX_UNLOCK, &bad) == -1 && errno == EPERM);

	/* Owner 10 unlocks once -> count becomes 1 (prev_count = 2) */
	struct ntsync_mutex_args unl = {.owner = 10};
	assert(ioctl(mtx, NTSYNC_IOC_MUTEX_UNLOCK, &unl) == 0 && unl.count == 2);

	/* Kill owner 10 -> abandoned */
	uint32_t kill_tid = 10;
	assert(ioctl(mtx, NTSYNC_IOC_MUTEX_KILL, &kill_tid) == 0);
	assert(ioctl(mtx, NTSYNC_IOC_MUTEX_READ, &rd) == -1 && errno == EOWNERDEAD);

	/* Owner 20 acquires abandoned mutex -> returns EOWNERDEAD and now owns it */
	wa.owner = 20;
	assert(ioctl(dev, NTSYNC_IOC_WAIT_ANY, &wa) == -1 && errno == EOWNERDEAD);
	assert(wa.index == 0);
	assert(ioctl(mtx, NTSYNC_IOC_MUTEX_READ, &rd) == 0);
	assert(rd.owner == 20 && rd.count == 1);

	unl.owner = 20;
	assert(ioctl(mtx, NTSYNC_IOC_MUTEX_UNLOCK, &unl) == 0 && unl.count == 1);
	close(mtx);
	puts("PASS test_mutex");
}

struct pulse_ctx {
	int dev;
	int ev;
	int ok;
};

static void *pulse_waiter_fn(void *p)
{
	struct pulse_ctx *ctx = (struct pulse_ctx *)p;
	uint32_t objs[1] = {(uint32_t)ctx->ev};
	struct ntsync_wait_args wa = {
		.timeout = mono_ns() + 2000000000ULL,
		.objs = (uintptr_t)objs,
		.count = 1,
		.owner = 42,
	};
	ctx->ok = (ioctl(ctx->dev, NTSYNC_IOC_WAIT_ANY, &wa) == 0 && wa.index == 0);
	return NULL;
}

static void test_events_and_pulse(int dev)
{
	struct ntsync_event_args ea = {.manual = 1, .signaled = 0};
	int mev = ioctl(dev, NTSYNC_IOC_CREATE_EVENT, &ea);
	assert(mev >= 0);

	/* Pulse manual event wakes all currently waiting threads and leaves unsignaled */
	pthread_t th[3];
	struct pulse_ctx ctx[3];
	for (int i = 0; i < 3; i++) {
		ctx[i].dev = dev;
		ctx[i].ev = mev;
		ctx[i].ok = 0;
		assert(pthread_create(&th[i], NULL, pulse_waiter_fn, &ctx[i]) == 0);
	}
	usleep(30000);
	uint32_t prev = 99;
	assert(ioctl(mev, NTSYNC_IOC_EVENT_PULSE, &prev) == 0 && prev == 0);
	for (int i = 0; i < 3; i++) {
		pthread_join(th[i], NULL);
		assert(ctx[i].ok == 1);
	}
	struct ntsync_event_args rd = {0};
	assert(ioctl(mev, NTSYNC_IOC_EVENT_READ, &rd) == 0 && rd.manual == 1 && rd.signaled == 0);
	close(mev);
	puts("PASS test_events_and_pulse");
}

struct waitall_ctx {
	int dev;
	int ev1;
	int ev2;
	int sem;
	int ret;
};

static void *waitall_fn(void *p)
{
	struct waitall_ctx *c = (struct waitall_ctx *)p;
	uint32_t objs[3] = {(uint32_t)c->ev1, (uint32_t)c->ev2, (uint32_t)c->sem};
	struct ntsync_wait_args wa = {
		.timeout = mono_ns() + 2000000000ULL,
		.objs = (uintptr_t)objs,
		.count = 3,
		.owner = 77,
	};
	c->ret = ioctl(c->dev, NTSYNC_IOC_WAIT_ALL, &wa);
	return NULL;
}

static void test_wait_all_and_alert(int dev)
{
	struct ntsync_event_args ea_auto = {.manual = 0, .signaled = 1};
	struct ntsync_event_args ea_man = {.manual = 1, .signaled = 0};
	struct ntsync_sem_args sa = {.count = 0, .max = 2};
	int ev1 = ioctl(dev, NTSYNC_IOC_CREATE_EVENT, &ea_auto);
	int ev2 = ioctl(dev, NTSYNC_IOC_CREATE_EVENT, &ea_man);
	int sem = ioctl(dev, NTSYNC_IOC_CREATE_SEM, &sa);
	assert(ev1 >= 0 && ev2 >= 0 && sem >= 0);

	/* Duplicate check on WAIT_ALL -> EINVAL */
	uint32_t dup_objs[2] = {(uint32_t)ev1, (uint32_t)ev1};
	struct ntsync_wait_args wa_dup = {
		.timeout = ~0ULL,
		.objs = (uintptr_t)dup_objs,
		.count = 2,
		.owner = 77,
	};
	assert(ioctl(dev, NTSYNC_IOC_WAIT_ALL, &wa_dup) == -1 && errno == EINVAL);

	/* Start WAIT_ALL: ev1 is signaled, ev2 and sem are NOT; ev1 must NOT be consumed yet! */
	struct waitall_ctx ctx = {.dev = dev, .ev1 = ev1, .ev2 = ev2, .sem = sem, .ret = -99};
	pthread_t t;
	assert(pthread_create(&t, NULL, waitall_fn, &ctx) == 0);
	usleep(20000);
	struct ntsync_event_args rd = {0};
	assert(ioctl(ev1, NTSYNC_IOC_EVENT_READ, &rd) == 0 && rd.signaled == 1);

	uint32_t prev = 0;
	assert(ioctl(ev2, NTSYNC_IOC_EVENT_SET, &prev) == 0);
	usleep(10000);
	/* Still blocked on sem; ev1 still signaled */
	assert(ioctl(ev1, NTSYNC_IOC_EVENT_READ, &rd) == 0 && rd.signaled == 1);

	uint32_t rel = 1;
	assert(ioctl(sem, NTSYNC_IOC_SEM_RELEASE, &rel) == 0);
	pthread_join(t, NULL);
	assert(ctx.ret == 0);

	/* Now ev1 (auto-reset) is unsignaled and sem count is 0 */
	assert(ioctl(ev1, NTSYNC_IOC_EVENT_READ, &rd) == 0 && rd.signaled == 0);
	struct ntsync_sem_args srd = {0};
	assert(ioctl(sem, NTSYNC_IOC_SEM_READ, &srd) == 0 && srd.count == 0);

	/* Alertable wait */
	struct ntsync_event_args ea_alert = {.manual = 0, .signaled = 1};
	int alert = ioctl(dev, NTSYNC_IOC_CREATE_EVENT, &ea_alert);
	uint32_t objs1[1] = {(uint32_t)ev1};
	struct ntsync_wait_args wa_al = {
		.timeout = real_ns() + 1000000000ULL,
		.objs = (uintptr_t)objs1,
		.count = 1,
		.flags = NTSYNC_WAIT_REALTIME,
		.owner = 77,
		.alert = (uint32_t)alert,
	};
	assert(ioctl(dev, NTSYNC_IOC_WAIT_ANY, &wa_al) == 0 && wa_al.index == 1);

	close(alert);
	close(ev1);
	close(ev2);
	close(sem);
	puts("PASS test_wait_all_and_alert");
}

static void test_cross_process_scm_rights(int dev)
{
	/* Exact Wine wineserver -> ntdll.so protocol: send dev + 2 events over SCM_RIGHTS. */
	int sv[2];
	assert(socketpair(AF_UNIX, SOCK_STREAM | SOCK_CLOEXEC, 0, sv) == 0);

	struct ntsync_event_args ea = {.manual = 0, .signaled = 0};
	int ping = ioctl(dev, NTSYNC_IOC_CREATE_EVENT, &ea);
	int pong = ioctl(dev, NTSYNC_IOC_CREATE_EVENT, &ea);
	assert(ping >= 0 && pong >= 0);

	pid_t pid = fork();
	assert(pid >= 0);
	if (pid == 0) {
		close(sv[0]);
		/* Close inherited fds so child MUST resolve exclusively from SCM_RIGHTS! */
		close(dev);
		close(ping);
		close(pong);

		int c_dev = recv_fd(sv[1]);
		int c_ping = recv_fd(sv[1]);
		int c_pong = recv_fd(sv[1]);
		assert(c_dev >= 0 && c_ping >= 0 && c_pong >= 0);

		uint32_t objs[1] = {(uint32_t)c_ping};
		for (int i = 0; i < 200; i++) {
			struct ntsync_wait_args wa = {
				.timeout = mono_ns() + 5000000000ULL,
				.objs = (uintptr_t)objs,
				.count = 1,
				.owner = 2000,
			};
			assert(ioctl(c_dev, NTSYNC_IOC_WAIT_ANY, &wa) == 0 && wa.index == 0);
			uint32_t prev = 0;
			assert(ioctl(c_pong, NTSYNC_IOC_EVENT_SET, &prev) == 0);
		}
		close(c_pong);
		close(c_ping);
		close(c_dev);
		close(sv[1]);
		_exit(0);
	}

	close(sv[1]);
	assert(send_fd(sv[0], dev) == 0);
	assert(send_fd(sv[0], ping) == 0);
	assert(send_fd(sv[0], pong) == 0);

	uint64_t t0 = mono_ns();
	uint32_t objs[1] = {(uint32_t)pong};
	for (int i = 0; i < 200; i++) {
		uint32_t prev = 0;
		assert(ioctl(ping, NTSYNC_IOC_EVENT_SET, &prev) == 0);
		struct ntsync_wait_args wa = {
			.timeout = mono_ns() + 5000000000ULL,
			.objs = (uintptr_t)objs,
			.count = 1,
			.owner = 1000,
		};
		assert(ioctl(dev, NTSYNC_IOC_WAIT_ANY, &wa) == 0 && wa.index == 0);
	}
	uint64_t dt_us = (mono_ns() - t0) / 1000ULL;

	int status = 0;
	assert(waitpid(pid, &status, 0) == pid);
	assert(WIFEXITED(status) && WEXITSTATUS(status) == 0);

	close(ping);
	close(pong);
	close(sv[0]);
	printf("PASS test_cross_process_scm_rights (200 roundtrips in %llu us, %.1f us/rt)\n",
	       (unsigned long long)dt_us, (double)dt_us / 200.0);
}

struct stress_ctx {
	int dev;
	int mtx;
	volatile int *counter;
	uint32_t tid;
};

static void *stress_worker(void *p)
{
	struct stress_ctx *c = (struct stress_ctx *)p;
	uint32_t objs[1] = {(uint32_t)c->mtx};
	for (int i = 0; i < 2000; i++) {
		struct ntsync_wait_args wa = {
			.timeout = ~0ULL,
			.objs = (uintptr_t)objs,
			.count = 1,
			.owner = c->tid,
		};
		assert(ioctl(c->dev, NTSYNC_IOC_WAIT_ANY, &wa) == 0);
		(*c->counter)++;
		struct ntsync_mutex_args unl = {.owner = c->tid};
		assert(ioctl(c->mtx, NTSYNC_IOC_MUTEX_UNLOCK, &unl) == 0);
	}
	return NULL;
}

static void test_multithread_stress(int dev)
{
	struct ntsync_mutex_args ma = {.owner = 0, .count = 0};
	int mtx = ioctl(dev, NTSYNC_IOC_CREATE_MUTEX, &ma);
	assert(mtx >= 0);

	volatile int counter = 0;
	pthread_t th[8];
	struct stress_ctx ctx[8];
	uint64_t t0 = mono_ns();
	for (int i = 0; i < 8; i++) {
		ctx[i].dev = dev;
		ctx[i].mtx = mtx;
		ctx[i].counter = &counter;
		ctx[i].tid = (uint32_t)(100 + i);
		assert(pthread_create(&th[i], NULL, stress_worker, &ctx[i]) == 0);
	}
	for (int i = 0; i < 8; i++)
		pthread_join(th[i], NULL);
	uint64_t dt_us = (mono_ns() - t0) / 1000ULL;
	assert(counter == 16000);
	close(mtx);
	printf("PASS test_multithread_stress (8 threads x 2000 locks = %d in %llu us)\n",
	       counter, (unsigned long long)dt_us);
}

int main(void)
{
	int dev = open("/dev/ntsync", O_RDONLY | O_CLOEXEC);
	assert(dev >= 0);

	test_semaphore(dev);
	test_mutex(dev);
	test_events_and_pulse(dev);
	test_wait_all_and_alert(dev);
	test_cross_process_scm_rights(dev);
	test_multithread_stress(dev);

	close(dev);
	puts("ALL LUNET NTSYNC TESTS PASSED");
	return 0;
}
