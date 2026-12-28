/*
 * Android can deny the route netlink bind used by guest glibc. In that case
 * expose the IPv4 interfaces available through the socket ioctls. In particular
 * Proton 11's nsiproxy assumes if_nameindex() succeeds while holding a mutex.
 * Keep the normal glibc path (including IPv6) whenever it works.
 */
#define _GNU_SOURCE
#ifndef LUNET_INTERFACES_STANDALONE
#include "vfs_internal.h"
#endif

#include <dlfcn.h>
#include <errno.h>
#include <ifaddrs.h>
#include <limits.h>
#include <net/if.h>
#include <pthread.h>
#include <stdbool.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/socket.h>
#include <unistd.h>

static struct if_nameindex *(*native_names)(void);
static int (*native_addrs)(struct ifaddrs **);
static pthread_once_t init_once = PTHREAD_ONCE_INIT;

static void resolve_interfaces(void)
{
	native_names = dlsym(RTLD_NEXT, "if_nameindex");
	native_addrs = dlsym(RTLD_NEXT, "getifaddrs");
}

static bool guest_denied(void)
{
	if (errno != EACCES && errno != EPERM)
		return false;
#ifdef LUNET_INTERFACES_STANDALONE
	/* PRoot already translates paths. Loading the interfaces-only DSO
	 * opts this guest into network discovery without a second VFS. */
	return true;
#else
	int error = errno;
	bool retry = lunet_vfs_is_active();
	errno = error;
	return retry;
#endif
}

/* Use the same IPv4 socket throughout a query. Guest glibc's if_nametoindex
 * tries AF_UNIX first, where Android may deny SIOCGIFINDEX. */
static int ipv4_snapshot(int fd, struct ifreq **out)
{
	struct ifconf conf = {0};
	if (ioctl(fd, SIOCGIFCONF, &conf) < 0)
		return -1;
	/* A full buffer is indistinguishable from truncation. Allow for links
	 * changing between calls and fail explicitly if the snapshot outgrows it. */
	const int slack = 4 * sizeof(struct ifreq);
	if (conf.ifc_len < 0 || conf.ifc_len > INT_MAX - slack) {
		errno = ENOBUFS;
		return -1;
	}
	int capacity = conf.ifc_len + slack;
	struct ifreq *rows = malloc(capacity);
	if (!rows)
		return -1;
	conf.ifc_req = rows;
	conf.ifc_len = capacity;
	if (ioctl(fd, SIOCGIFCONF, &conf) < 0) {
		free(rows);
		return -1;
	}
	if (conf.ifc_len < 0 || conf.ifc_len >= capacity || conf.ifc_len % sizeof(*rows)) {
		free(rows);
		errno = ENOBUFS;
		return -1;
	}
	*out = rows;
	return conf.ifc_len / sizeof(*rows);
}

/* Linux glibc freeifaddrs() frees a single allocation at the head. */
struct ipv4_entry {
	struct ifaddrs item;
	char name[IFNAMSIZ];
	struct sockaddr address, mask, peer;
};

static int ipv4_list(int fd, struct ifaddrs **out)
{
	struct ifreq *rows;
	int count = ipv4_snapshot(fd, &rows);
	if (count < 0)
		return -1;
	struct ipv4_entry *entries = calloc(count, sizeof(*entries));
	if (!entries && count)
		goto fail;
	size_t used = 0;
	for (int i = 0; i < count; i++) {
		struct ifreq req = rows[i];
		if (req.ifr_addr.sa_family != AF_INET)
			continue;
		if (ioctl(fd, SIOCGIFFLAGS, &req) < 0) {
			if (errno == ENODEV)
				continue;
			free(entries);
			goto fail;
		}
		struct ipv4_entry *e = &entries[used++];
		memcpy(e->name, req.ifr_name, IFNAMSIZ - 1);
		e->address = rows[i].ifr_addr;
		e->item.ifa_name = e->name;
		e->item.ifa_flags = (unsigned short)req.ifr_flags;
		e->item.ifa_addr = &e->address;
		if (!ioctl(fd, SIOCGIFNETMASK, &req)) {
			e->mask = req.ifr_netmask;
			e->item.ifa_netmask = &e->mask;
		}
		if ((e->item.ifa_flags & IFF_BROADCAST) && !ioctl(fd, SIOCGIFBRDADDR, &req)) {
			e->peer = req.ifr_broadaddr;
			e->item.ifa_broadaddr = &e->peer;
		} else if ((e->item.ifa_flags & IFF_POINTOPOINT) && !ioctl(fd, SIOCGIFDSTADDR, &req)) {
			e->peer = req.ifr_dstaddr;
			e->item.ifa_dstaddr = &e->peer;
		}
		if (used > 1)
			entries[used - 2].item.ifa_next = &e->item;
	}
	free(rows);
	if (!used)
		free(entries);
	*out = used ? &entries->item : NULL;
	return 0;
fail:
	free(rows);
	return -1;
}

int getifaddrs(struct ifaddrs **out)
{
	pthread_once(&init_once, resolve_interfaces);
	if (!native_addrs) {
		errno = ENOSYS;
		return -1;
	}
	int rc = native_addrs(out);
	if (!rc || !guest_denied())
		return rc;
	int fd = socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
	if (fd < 0)
		return -1;
	rc = ipv4_list(fd, out);
	int error = errno;
	close(fd);
	errno = error;
	return rc;
}

static struct if_nameindex *ipv4_names(int fd)
{
	struct ifreq *rows;
	int count = ipv4_snapshot(fd, &rows);
	if (count < 0)
		return NULL;
	/* glibc if_freenameindex() frees each name and then the terminated array. */
	struct if_nameindex *names = calloc(count + 1, sizeof(*names));
	size_t used = 0;
	for (int row = 0; names && row < count; row++) {
		struct ifreq req = rows[row];
		if (ioctl(fd, SIOCGIFINDEX, &req) < 0) {
			if (errno == ENODEV)
				continue;
			goto fail;
		}
		unsigned int index = req.ifr_ifindex;
		size_t i = 0;
		while (i < used && names[i].if_index != index)
			i++;
		if (i != used)
			continue;
		names[i].if_name = strndup(req.ifr_name, IFNAMSIZ - 1);
		if (!names[i].if_name)
			goto fail;
		names[used++].if_index = index;
	}
	free(rows);
	return names;
fail:
	if_freenameindex(names);
	free(rows);
	return NULL;
}

struct if_nameindex *if_nameindex(void)
{
	pthread_once(&init_once, resolve_interfaces);
	if (!native_names) {
		errno = ENOSYS;
		return NULL;
	}
	struct if_nameindex *names = native_names();
	if (names || !guest_denied())
		return names;
	int fd = socket(AF_INET, SOCK_DGRAM | SOCK_CLOEXEC, 0);
	if (fd < 0)
		return NULL;
	names = ipv4_names(fd);
	int error = errno;
	close(fd);
	errno = error;
	return names;
}
