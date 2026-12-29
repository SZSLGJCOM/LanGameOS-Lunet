/*
 * dns_vfs.c — Clean-room VFS-aware DNS resolver for liblunet-vfs.so on Android.
 *
 * Why: glibc's internal getaddrinfo()/gethostbyname() reads /etc/resolv.conf, /etc/hosts,
 * and /etc/services via hidden non-PLT syscalls, which bypass LD_PRELOAD VFS translation.
 * On Android there is no /etc/resolv.conf, so glibc falls back to 127.0.0.1:53 and fails
 * every DNS lookup (EAI_AGAIN / NoLAN).
 *
 * How:
 *   - Interposes getaddrinfo(), gethostbyname(), gethostbyname2(), gethostbyname_r(), and
 *     gethostbyname2_r().
 *   - Resolves names from VFS-translated /etc/hosts and RFC 1035 UDP/TCP queries to the
 *     nameservers in VFS-translated /etc/resolv.conf (plus /etc/services lookup for named
 *     services like "http"/"https").
 *   - Hands resolved numeric IP strings with AI_NUMERICHOST|AI_NUMERICSERV to real glibc
 *     getaddrinfo(), keeping freeaddrinfo() 100% glibc-native with zero allocator mismatch.
 */
#define _GNU_SOURCE
#include "vfs_internal.h"

#include <arpa/inet.h>
#include <ctype.h>
#include <dlfcn.h>
#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <net/if.h>
#include <netdb.h>
#include <netinet/in.h>
#include <poll.h>
#include <pthread.h>
#include <stdatomic.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/types.h>
#include <time.h>
#include <unistd.h>

#define DNS_MAX_NS       6
#define DNS_MAX_ADDRS    16
#define DNS_MAX_PACKET   1500
#define DNS_TYPE_A       1u
#define DNS_TYPE_CNAME   5u
#define DNS_TYPE_AAAA    28u
#define DNS_CLASS_IN     1u

struct dns_ns {
	int family;
	union {
		struct sockaddr_in v4;
		struct sockaddr_in6 v6;
	} sa;
	socklen_t salen;
};

struct dns_addr {
	int family;
	char ip[INET6_ADDRSTRLEN];
};

static int (*r_getaddrinfo)(const char *, const char *, const struct addrinfo *, struct addrinfo **);
static struct hostent *(*r_gethostbyname)(const char *);
static struct hostent *(*r_gethostbyname2)(const char *, int);
static int (*r_gethostbyname_r)(const char *, struct hostent *, char *, size_t,
				struct hostent **, int *);
static int (*r_gethostbyname2_r)(const char *, int, struct hostent *, char *, size_t,
				 struct hostent **, int *);
static pthread_once_t g_dns_init_once = PTHREAD_ONCE_INIT;

static void dns_init_once(void)
{
	r_getaddrinfo     = dlsym(RTLD_NEXT, "getaddrinfo");
	r_gethostbyname   = dlsym(RTLD_NEXT, "gethostbyname");
	r_gethostbyname2  = dlsym(RTLD_NEXT, "gethostbyname2");
	r_gethostbyname_r = dlsym(RTLD_NEXT, "gethostbyname_r");
	r_gethostbyname2_r = dlsym(RTLD_NEXT, "gethostbyname2_r");
}

static bool is_numeric_ip(const char *s, int *family_out)
{
	if (!s || !s[0])
		return false;
	struct in_addr a4;
	if (inet_pton(AF_INET, s, &a4) == 1) {
		if (family_out)
			*family_out = AF_INET;
		return true;
	}
	/* Strip optional IPv6 %scope for numeric check. */
	char tmp[INET6_ADDRSTRLEN + 32];
	const char *pct = strchr(s, '%');
	const char *chk = s;
	if (pct) {
		size_t l = (size_t)(pct - s);
		if (l == 0 || l >= sizeof(tmp))
			return false;
		memcpy(tmp, s, l);
		tmp[l] = '\0';
		chk = tmp;
	}
	struct in6_addr a6;
	if (inet_pton(AF_INET6, chk, &a6) == 1) {
		if (family_out)
			*family_out = AF_INET6;
		return true;
	}
	return false;
}

static uint16_t dns_port(void)
{
	const char *env = getenv("LUNET_VFS_DNS_PORT");
	if (env && env[0]) {
		long p = strtol(env, NULL, 10);
		if (p > 0 && p <= 65535)
			return (uint16_t)p;
	}
	return 53u;
}

static bool read_vfs_text_file(const char *guest_path, char *buf, size_t buf_sz, struct stat *identity)
{
	char host[PATH_MAX];
	if (!lunet_vfs_translate_guest(AT_FDCWD, guest_path, true, host, sizeof(host)))
		return false;
	int fd = lunet_vfs_raw_openat(AT_FDCWD, host, O_RDONLY | O_CLOEXEC, 0);
	if (fd < 0)
		return false;
	if (identity && fstat(fd, identity) < 0)
		identity->st_ino = 0;
	size_t total = 0;
	while (total + 1 < buf_sz) {
		ssize_t n = read(fd, buf + total, buf_sz - 1 - total);
		if (n > 0)
			total += (size_t)n;
		else if (n < 0 && errno == EINTR)
			continue;
		else
			break;
	}
	close(fd);
	buf[total] = '\0';
	return total > 0;
}

static void add_unique_addr(struct dns_addr *out, int *count, int family, const char *ip)
{
	if (*count >= DNS_MAX_ADDRS)
		return;
	for (int i = 0; i < *count; i++) {
		if (out[i].family == family && strcmp(out[i].ip, ip) == 0)
			return;
	}
	out[*count].family = family;
	snprintf(out[*count].ip, sizeof(out[*count].ip), "%s", ip);
	(*count)++;
}

static int lookup_vfs_hosts(const char *node, int req_family, struct dns_addr *out,
			    char *canon_out, size_t canon_sz)
{
	int count = 0;
	char host_path[PATH_MAX];
	if (lunet_vfs_translate_guest(AT_FDCWD, "/etc/hosts", true, host_path, sizeof(host_path))) {
		FILE *fp = lunet_vfs_raw_fopen(host_path, "re");
		if (fp) {
			char line_buf[2048];
			while (fgets(line_buf, sizeof(line_buf), fp)) {
				size_t ll = strlen(line_buf);
				if (ll > 0 && line_buf[ll - 1] != '\n') {
					int ch;
					while ((ch = fgetc(fp)) != EOF && ch != '\n') {}
				}
				char *hash = strchr(line_buf, '#');
				if (hash)
					*hash = '\0';
				char *tok = line_buf;
				while (*tok && isspace((unsigned char)*tok))
					tok++;
				if (!*tok)
					continue;
				char *ip_tok = tok;
				while (*tok && !isspace((unsigned char)*tok))
					tok++;
				if (!*tok)
					continue;
				*tok++ = '\0';

				int fam = AF_UNSPEC;
				if (!is_numeric_ip(ip_tok, &fam))
					continue;
				if (req_family != AF_UNSPEC && req_family != fam)
					continue;

				const char *first_alias = NULL;
				while (*tok) {
					while (*tok && isspace((unsigned char)*tok))
						tok++;
					if (!*tok)
						break;
					char *alias = tok;
					while (*tok && !isspace((unsigned char)*tok))
						tok++;
					if (*tok)
						*tok++ = '\0';
					if (!first_alias)
						first_alias = alias;
					if (strcasecmp(alias, node) == 0) {
						add_unique_addr(out, &count, fam, ip_tok);
						if (canon_out && canon_sz > 0 && !canon_out[0] && first_alias)
							snprintf(canon_out, canon_sz, "%s", first_alias);
						break;
					}
				}
			}
			fclose(fp);
		}
	}
	if (count == 0 && (strcasecmp(node, "localhost") == 0 ||
			   strcasecmp(node, "localhost.localdomain") == 0)) {
		if (req_family == AF_UNSPEC || req_family == AF_INET)
			add_unique_addr(out, &count, AF_INET, "127.0.0.1");
		if (req_family == AF_UNSPEC || req_family == AF_INET6)
			add_unique_addr(out, &count, AF_INET6, "::1");
		if (canon_out && canon_sz > 0 && !canon_out[0])
			snprintf(canon_out, canon_sz, "localhost");
	}
	return count;
}

static int parse_resolv_nameservers(struct dns_ns *ns_out, int max_ns, struct stat *identity)
{
	int count = 0;
	uint16_t port = dns_port();
	char buf[8192];
	if (read_vfs_text_file("/etc/resolv.conf", buf, sizeof(buf), identity)) {
		char *p = buf;
		while (*p && count < max_ns) {
			char *line = p;
			char *nl = strchr(p, '\n');
			if (nl) {
				*nl = '\0';
				p = nl + 1;
			} else {
				p += strlen(p);
			}
			char *hash = strchr(line, '#');
			if (hash)
				*hash = '\0';
			char *semi = strchr(line, ';');
			if (semi)
				*semi = '\0';
			while (*line && isspace((unsigned char)*line))
				line++;
			if (strncmp(line, "nameserver", 10) != 0 || !isspace((unsigned char)line[10]))
				continue;
			char *addr = line + 10;
			while (*addr && isspace((unsigned char)*addr))
				addr++;
			char *end = addr;
			while (*end && !isspace((unsigned char)*end))
				end++;
			*end = '\0';
			if (!*addr)
				continue;

			struct in_addr a4;
			if (inet_pton(AF_INET, addr, &a4) == 1) {
				memset(&ns_out[count], 0, sizeof(ns_out[count]));
				ns_out[count].family = AF_INET;
				ns_out[count].sa.v4.sin_family = AF_INET;
				ns_out[count].sa.v4.sin_port = htons(port);
				ns_out[count].sa.v4.sin_addr = a4;
				ns_out[count].salen = sizeof(struct sockaddr_in);
				count++;
				continue;
			}
			char ip6[INET6_ADDRSTRLEN];
			unsigned int scope_id = 0;
			char *pct = strchr(addr, '%');
			if (pct) {
				size_t l = (size_t)(pct - addr);
				if (l == 0 || l >= sizeof(ip6))
					continue;
				memcpy(ip6, addr, l);
				ip6[l] = '\0';
				scope_id = if_nametoindex(pct + 1);
				if (scope_id == 0)
					scope_id = (unsigned int)strtoul(pct + 1, NULL, 10);
			} else {
				if (strlen(addr) >= sizeof(ip6))
					continue;
				strcpy(ip6, addr);
			}
			struct in6_addr a6;
			if (inet_pton(AF_INET6, ip6, &a6) == 1) {
				/* Skip link-local IPv6 without a valid scope id (unroutable). */
				if (IN6_IS_ADDR_LINKLOCAL(&a6) && scope_id == 0)
					continue;
				memset(&ns_out[count], 0, sizeof(ns_out[count]));
				ns_out[count].family = AF_INET6;
				ns_out[count].sa.v6.sin6_family = AF_INET6;
				ns_out[count].sa.v6.sin6_port = htons(port);
				ns_out[count].sa.v6.sin6_addr = a6;
				ns_out[count].sa.v6.sin6_scope_id = scope_id;
				ns_out[count].salen = sizeof(struct sockaddr_in6);
				count++;
			}
		}
	}
	/* Android can report no resolvers while offline or on a VPN. */
	return count;
}

/* Encode DNS QNAME ("a.b.com" -> "\x01a\x01b\x03com\x00"). Returns bytes written or -1. */
static int dns_encode_qname(const char *host, uint8_t *out, size_t out_sz)
{
	size_t pos = 0;
	const char *p = host;
	while (*p) {
		const char *dot = strchr(p, '.');
		size_t len = dot ? (size_t)(dot - p) : strlen(p);
		if (len == 0) {
			if (dot && dot[1] == '\0')
				break; /* trailing dot */
			return -1;
		}
		if (len > 63 || pos + 1 + len + 1 > out_sz)
			return -1;
		out[pos++] = (uint8_t)len;
		memcpy(out + pos, p, len);
		pos += len;
		if (!dot)
			break;
		p = dot + 1;
	}
	if (pos + 1 > out_sz)
		return -1;
	out[pos++] = 0;
	return (int)pos;
}

/* Decode a compressed RFC 1035 domain name at offset *off into dotted ASCII string. */
static bool dns_decode_name(const uint8_t *pkt, size_t pkt_len, size_t *off,
			    char *out, size_t out_sz)
{
	size_t pos = *off;
	bool jumped = false;
	size_t end_off = 0;
	int jumps = 0;
	size_t w = 0;

	if (out_sz == 0)
		return false;
	out[0] = '\0';

	while (pos < pkt_len) {
		uint8_t len = pkt[pos];
		if (len == 0) {
			pos++;
			*off = jumped ? end_off : pos;
			out[w] = '\0';
			return true;
		}
		if ((len & 0xC0u) == 0xC0u) {
			if (pos + 1 >= pkt_len || ++jumps > 32)
				return false;
			if (!jumped) {
				end_off = pos + 2;
				jumped = true;
			}
			size_t ptr = ((size_t)(len & 0x3Fu) << 8) | (size_t)pkt[pos + 1];
			if (ptr >= pkt_len)
				return false;
			pos = ptr;
		} else if ((len & 0xC0u) == 0) {
			pos++;
			if (pos + len > pkt_len)
				return false;
			if (w > 0) {
				if (w + 1 >= out_sz)
					return false;
				out[w++] = '.';
			}
			if (w + len >= out_sz)
				return false;
			memcpy(out + w, pkt + pos, len);
			w += len;
			pos += len;
		} else {
			return false;
		}
	}
	return false;
}

static ssize_t dns_exchange_tcp(const struct dns_ns *ns, const uint8_t *q, size_t qlen,
				uint8_t *resp, size_t resp_cap)
{
	int fd = socket(ns->family, SOCK_STREAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
	if (fd < 0)
		return -1;
	int rc = connect(fd, (const struct sockaddr *)&ns->sa, ns->salen);
	if (rc < 0 && errno != EINPROGRESS) {
		close(fd);
		return -1;
	}
	struct pollfd pfd = { .fd = fd, .events = POLLOUT };
	if (poll(&pfd, 1, 1500) <= 0) {
		close(fd);
		return -1;
	}
	int so_err = 0;
	socklen_t sl = sizeof(so_err);
	if (getsockopt(fd, SOL_SOCKET, SO_ERROR, &so_err, &sl) != 0 || so_err != 0) {
		close(fd);
		return -1;
	}
	uint8_t hdr[2] = { (uint8_t)(qlen >> 8), (uint8_t)(qlen & 0xFFu) };
	if (send(fd, hdr, 2, MSG_NOSIGNAL) != 2 ||
	    send(fd, q, qlen, MSG_NOSIGNAL) != (ssize_t)qlen) {
		close(fd);
		return -1;
	}
	uint8_t rlen_buf[2];
	size_t got = 0;
	while (got < 2) {
		pfd.events = POLLIN;
		if (poll(&pfd, 1, 1500) <= 0) {
			close(fd);
			return -1;
		}
		ssize_t n = recv(fd, rlen_buf + got, 2 - got, 0);
		if (n <= 0) {
			close(fd);
			return -1;
		}
		got += (size_t)n;
	}
	size_t want = ((size_t)rlen_buf[0] << 8) | (size_t)rlen_buf[1];
	if (want < 12 || want > resp_cap) {
		close(fd);
		return -1;
	}
	got = 0;
	while (got < want) {
		pfd.events = POLLIN;
		if (poll(&pfd, 1, 1500) <= 0) {
			close(fd);
			return -1;
		}
		ssize_t n = recv(fd, resp + got, want - got, 0);
		if (n <= 0) {
			close(fd);
			return -1;
		}
		got += (size_t)n;
	}
	close(fd);
	return (ssize_t)got;
}

static ssize_t dns_exchange(const struct dns_ns *ns, const uint8_t *q, size_t qlen,
			    int timeout_ms, uint8_t *resp, size_t resp_cap)
{
	int fd = socket(ns->family, SOCK_DGRAM | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
	if (fd < 0)
		return -1;
	if (connect(fd, (const struct sockaddr *)&ns->sa, ns->salen) != 0) {
		close(fd);
		return -1;
	}
	struct pollfd pfd = { .fd = fd, .events = POLLIN };
	ssize_t n = -1;
	if (send(fd, q, qlen, MSG_NOSIGNAL) == (ssize_t)qlen &&
	    poll(&pfd, 1, timeout_ms) > 0 && (pfd.revents & POLLIN))
		n = recv(fd, resp, resp_cap, 0);
	close(fd);
	if (n < 12 || memcmp(resp, q, 2) || !(resp[2] & 0x80))
		return -1;
	if (resp[2] & 0x02) {
		n = dns_exchange_tcp(ns, q, qlen, resp, resp_cap);
		if (n < 12 || memcmp(resp, q, 2) || (resp[2] & 0x82) != 0x80)
			return -1;
	}
	return n;
}

/* SteamPipe repeatedly resolves a small set of delivery hosts. Cache only
 * positive answers in the Steam process. Android atomically replaces the
 * resolver file on network changes, even when two routers share an IP. */
#define CONTENT_CACHE_SIZE 16
#define CONTENT_MAX_TTL 30u
struct content_answer {
	char host[256], canon[256];
	uint16_t type;
	struct stat resolver;
	time_t expires;
	int count;
	struct dns_addr addrs[DNS_MAX_ADDRS];
};

static struct content_answer content_cache[CONTENT_CACHE_SIZE];
static pthread_mutex_t content_lock = PTHREAD_MUTEX_INITIALIZER;

static bool steam_content_host(const char *host)
{
	/* SteamPipe also assigns regional CDN names directly. Match those
	 * exactly; the Steam client still chooses the host and Android its DNS. */
	static const char *const regional[] = {
		"dl.steam.clngaa.com", "st.dl.eccdnx.com", "xz.pphimalayanrt.com"
	};
	const char suffix[] = ".steamcontent.com";
	size_t len = strlen(host);
	if (len >= sizeof(content_cache[0].host) || !lunet_vfs_is_steam())
		return false;
	if (len >= sizeof(suffix) && !strcasecmp(host + len - (sizeof(suffix) - 1), suffix))
		return true;
	for (size_t i = 0; i < sizeof(regional) / sizeof(*regional); i++)
		if (!strcasecmp(host, regional[i]))
			return true;
	return false;
}

static int content_lookup(const char *host, uint16_t type, const struct stat *resolver,
			  struct dns_addr *out, char *canon_out, size_t canon_sz)
{
	struct timespec now;
	if (clock_gettime(CLOCK_BOOTTIME, &now) || pthread_mutex_trylock(&content_lock))
		return 0;
	int count = 0;
	for (unsigned i = 0; i < CONTENT_CACHE_SIZE; i++) {
		const struct content_answer *answer = &content_cache[i];
		const struct stat *seen = &answer->resolver;
		if (answer->expires <= now.tv_sec || answer->type != type ||
		    seen->st_dev != resolver->st_dev || seen->st_ino != resolver->st_ino ||
		    seen->st_mtim.tv_sec != resolver->st_mtim.tv_sec ||
		    seen->st_mtim.tv_nsec != resolver->st_mtim.tv_nsec || strcasecmp(answer->host, host))
			continue;
		count = answer->count;
		memcpy(out, answer->addrs, count * sizeof(*out));
		if (canon_out && canon_sz)
			snprintf(canon_out, canon_sz, "%s", answer->canon);
		break;
	}
	pthread_mutex_unlock(&content_lock);
	return count;
}

static void content_save(const char *host, uint16_t type, const struct stat *resolver,
			 const struct dns_addr *addrs, int count, const char *canon, uint32_t ttl)
{
	static unsigned next;
	struct timespec now;
	if (clock_gettime(CLOCK_BOOTTIME, &now) || pthread_mutex_trylock(&content_lock))
		return;
	struct content_answer *answer = &content_cache[next++ % CONTENT_CACHE_SIZE];
	strcpy(answer->host, host);
	strcpy(answer->canon, canon);
	answer->type = type;
	answer->resolver = *resolver;
	answer->expires = now.tv_sec + ttl;
	answer->count = count;
	memcpy(answer->addrs, addrs, count * sizeof(*addrs));
	pthread_mutex_unlock(&content_lock);
}

/* Query A or AAAA. Returns the address count, or -1 on network failure. */
static int dns_query_type(const char *host, uint16_t qtype, const struct dns_ns *nss, int ns_count,
			  struct dns_addr *out, int *rcode_out,
			  char *canon_out, size_t canon_sz, const struct stat *resolver)
{
	if (resolver && resolver->st_ino) {
		int cached = content_lookup(host, qtype, resolver, out, canon_out, canon_sz);
		if (cached)
			return cached;
	}
	uint8_t pkt[512];
	static _Atomic uint32_t g_tx_seq = 0x1357u;
	uint16_t txid = (uint16_t)((atomic_fetch_add(&g_tx_seq, 1u) ^ (uint32_t)getpid()) & 0xFFFFu);

	memset(pkt, 0, 12);
	pkt[0] = (uint8_t)(txid >> 8);
	pkt[1] = (uint8_t)(txid & 0xFFu);
	pkt[2] = 0x01; /* RD = 1 (recursion desired) */
	pkt[5] = 1;    /* QDCOUNT = 1 */

	int qn_len = dns_encode_qname(host, pkt + 12, sizeof(pkt) - 16);
	if (qn_len < 0)
		return -1;
	size_t qlen = 12u + (size_t)qn_len;
	pkt[qlen++] = (uint8_t)(qtype >> 8);
	pkt[qlen++] = (uint8_t)(qtype & 0xFFu);
	pkt[qlen++] = (uint8_t)(DNS_CLASS_IN >> 8);
	pkt[qlen++] = (uint8_t)(DNS_CLASS_IN & 0xFFu);

	uint8_t resp[DNS_MAX_PACKET];
	bool got_reply = false;
	/* Try the other resolvers before retrying a stalled one. Keep the second
	 * pass for high-latency networks and never query outside Android's list. */
	bool refused[DNS_MAX_NS] = { false };
	bool rotate = resolver && ns_count > 1;
	for (int attempt = 0; attempt < 2 * ns_count; attempt++) {
		int i = rotate ? attempt % ns_count : attempt / 2;
		if (refused[i])
			continue;
		bool retry = rotate ? attempt >= ns_count : attempt % 2;
		int timeout = retry ? 1800 : (rotate ? 300 : 1200);
		ssize_t rlen = dns_exchange(&nss[i], pkt, qlen, timeout, resp, sizeof(resp));
		if (rlen < 12)
			continue;
		got_reply = true;
		uint16_t flags = (uint16_t)(((uint16_t)resp[2] << 8) | resp[3]);
		int rcode = (int)(flags & 0x000Fu);
		if (rcode_out)
			*rcode_out = rcode;
		if (rcode == 2 /* SERVFAIL */ || rcode == 5 /* REFUSED */) {
			refused[i] = true;
			continue;
		}
		if (rcode != 0)
			return 0; /* NXDOMAIN / NOTIMP / FORMERR */

		uint16_t qdcount = (uint16_t)(((uint16_t)resp[4] << 8) | resp[5]);
		uint16_t ancount = (uint16_t)(((uint16_t)resp[6] << 8) | resp[7]);
		size_t off = 12;
		char name[256];
		if (qdcount != 1 || !dns_decode_name(resp, (size_t)rlen, &off, name, sizeof(name)) ||
		    off + 4 > (size_t)rlen || memcmp(resp + off, pkt + qlen - 4, 4))
			continue;
		off += 4;

		int count = 0;
		uint32_t ttl = strcasecmp(name, host) ? 0 : CONTENT_MAX_TTL;
		char canonical[256] = "";
		for (uint16_t a = 0; a < ancount; a++) {
			if (!dns_decode_name(resp, (size_t)rlen, &off, name, sizeof(name)) ||
			    off + 10 > (size_t)rlen) {
				ttl = 0;
				break;
			}
			uint16_t rtype = (uint16_t)(((uint16_t)resp[off] << 8) | resp[off + 1]);
			uint16_t rclass = (uint16_t)(((uint16_t)resp[off + 2] << 8) | resp[off + 3]);
			uint16_t rdlen = (uint16_t)(((uint16_t)resp[off + 8] << 8) | resp[off + 9]);
			uint32_t life;
			memcpy(&life, resp + off + 4, sizeof(life));
			life = ntohl(life);
			/* Bound the whole answer by the shortest TTL, including aliases. */
			if (life > INT32_MAX || strcasecmp(name, canonical[0] ? canonical : host))
				ttl = 0;
			else if (life < ttl)
				ttl = life;
			off += 10;
			if (off + rdlen > (size_t)rlen) {
				ttl = 0;
				break;
			}
			if (rclass == DNS_CLASS_IN && rtype == DNS_TYPE_CNAME) {
				size_t cname_off = off;
				if (!dns_decode_name(resp, (size_t)rlen, &cname_off, canonical, sizeof(canonical)) ||
				    !canonical[0] || cname_off != off + rdlen) {
					canonical[0] = '\0';
					ttl = 0;
				}
			} else if (rclass == DNS_CLASS_IN && rtype == DNS_TYPE_A && rdlen == 4 &&
				   qtype == DNS_TYPE_A) {
				char ip[INET_ADDRSTRLEN];
				if (inet_ntop(AF_INET, resp + off, ip, sizeof(ip)))
					add_unique_addr(out, &count, AF_INET, ip);
			} else if (rclass == DNS_CLASS_IN && rtype == DNS_TYPE_AAAA && rdlen == 16 &&
				   qtype == DNS_TYPE_AAAA) {
				char ip[INET6_ADDRSTRLEN];
				if (inet_ntop(AF_INET6, resp + off, ip, sizeof(ip)))
					add_unique_addr(out, &count, AF_INET6, ip);
			}
			off += rdlen;
		}
		if (canon_out && canon_sz)
			snprintf(canon_out, canon_sz, "%s", canonical);
		if (resolver && resolver->st_ino && count && ttl)
			content_save(host, qtype, resolver, out, count, canonical, ttl);
		return count;
	}
	return got_reply ? 0 : -1;
}

/* Resolve a named service (e.g. "http", "https") to numeric port string via common table + VFS /etc/services. */
static bool resolve_service_port(const char *service, int socktype, char *port_out, size_t out_sz)
{
	if (!service || !service[0])
		return false;
	bool all_digits = true;
	for (const char *p = service; *p; p++) {
		if (!isdigit((unsigned char)*p)) {
			all_digits = false;
			break;
		}
	}
	if (all_digits) {
		snprintf(port_out, out_sz, "%s", service);
		return true;
	}
	static const struct { const char *name; const char *port; } common[] = {
		{ "http", "80" }, { "https", "443" }, { "ws", "80" }, { "wss", "443" },
		{ "domain", "53" }, { "ntp", "123" }, { "ssh", "22" }, { "ftp", "21" },
		{ "smtp", "25" }, { "http-alt", "8080" },
	};
	for (size_t i = 0; i < sizeof(common) / sizeof(common[0]); i++) {
		if (strcasecmp(service, common[i].name) == 0) {
			snprintf(port_out, out_sz, "%s", common[i].port);
			return true;
		}
	}
	const char *want_proto = (socktype == SOCK_DGRAM) ? "udp" : "tcp";
	char host_path[PATH_MAX];
	if (lunet_vfs_translate_guest(AT_FDCWD, "/etc/services", true, host_path, sizeof(host_path))) {
		FILE *fp = lunet_vfs_raw_fopen(host_path, "re");
		if (fp) {
			char line_buf[1024];
			bool found = false;
			while (fgets(line_buf, sizeof(line_buf), fp)) {
				size_t ll = strlen(line_buf);
				if (ll > 0 && line_buf[ll - 1] != '\n') {
					int ch;
					while ((ch = fgetc(fp)) != EOF && ch != '\n') {}
				}
				char *line = line_buf;
				char *hash = strchr(line, '#');
				if (hash)
					*hash = '\0';
				while (*line && isspace((unsigned char)*line))
					line++;
				if (!*line)
					continue;
				char *sname = line;
				while (*line && !isspace((unsigned char)*line))
					line++;
				if (!*line)
					continue;
				*line++ = '\0';
				while (*line && isspace((unsigned char)*line))
					line++;
				char *pproto = line;
				while (*line && !isspace((unsigned char)*line))
					line++;
				if (*line)
					*line++ = '\0';
				char *slash = strchr(pproto, '/');
				if (!slash)
					continue;
				*slash = '\0';
				const char *proto = slash + 1;
				if (socktype != 0 && strcasecmp(proto, want_proto) != 0)
					continue;
				bool match = (strcasecmp(sname, service) == 0);
				while (!match && *line) {
					while (*line && isspace((unsigned char)*line))
						line++;
					if (!*line)
						break;
					char *alias = line;
					while (*line && !isspace((unsigned char)*line))
						line++;
					if (*line)
						*line++ = '\0';
					if (strcasecmp(alias, service) == 0)
						match = true;
				}
				if (match) {
					snprintf(port_out, out_sz, "%s", pproto);
					found = true;
					break;
				}
			}
			fclose(fp);
			if (found)
				return true;
		}
	}
	return false;
}

/* SteamApiRoute tests TLS while the guest starts. This file is only a ranking
 * hint. It can neither add addresses to DNS nor override /etc/hosts. */
static void prefer_steam_api(struct dns_addr *addrs, int count)
{
	char path[PATH_MAX];
	if (!lunet_vfs_translate_guest(AT_FDCWD, "/run/lunet/steam-api.preferred", false, path, sizeof(path)))
		return;
	int fd = lunet_vfs_raw_openat(AT_FDCWD, path, O_RDONLY | O_CLOEXEC | O_NONBLOCK | O_NOFOLLOW, 0);
	if (fd < 0)
		return;
	struct stat st;
	char ip[INET_ADDRSTRLEN];
	time_t now = time(NULL);
	ssize_t len = 0;
	if (fstat(fd, &st) == 0 && S_ISREG(st.st_mode) && st.st_mtime <= now &&
	    now - st.st_mtime <= 90 && st.st_size > 0 && st.st_size < (off_t)sizeof(ip))
		len = read(fd, ip, sizeof(ip));
	close(fd);
	if (len <= 0 || len != st.st_size)
		return;
	for (int i = 0; i < count; i++) {
		if (addrs[i].family != AF_INET || strlen(addrs[i].ip) != (size_t)len ||
		    memcmp(addrs[i].ip, ip, (size_t)len))
			continue;
		struct dns_addr preferred = addrs[i];
		memmove(addrs + 1, addrs, i * sizeof(*addrs));
		addrs[0] = preferred;
		static _Atomic bool logged;
		if (!atomic_exchange(&logged, true))
			fprintf(stderr, "lunet-vfs: Steam API TLS candidate %s\n", i ? "promoted" : "already first");
		return;
	}
}

static int resolve_host_vfs(const char *node, int req_family, struct dns_addr *addrs,
			    int *gai_err_out, char *canon_out, size_t canon_sz)
{
	if (canon_out && canon_sz > 0)
		canon_out[0] = '\0';

	int count = lookup_vfs_hosts(node, req_family, addrs, canon_out, canon_sz);
	if (count > 0)
		return count;

	struct dns_ns nss[DNS_MAX_NS];
	struct stat identity;
	struct stat *resolver = steam_content_host(node) ? &identity : NULL;
	int ns_count = parse_resolv_nameservers(nss, DNS_MAX_NS, resolver);
	if (!ns_count) {
		if (gai_err_out)
			*gai_err_out = EAI_AGAIN;
		return 0;
	}
	int rcode = 0;
	uint16_t type = req_family == AF_INET6 ? DNS_TYPE_AAAA : DNS_TYPE_A;
	count = dns_query_type(node, type, nss, ns_count, addrs, &rcode, canon_out, canon_sz, resolver);
	bool any_reply = count >= 0;
	if (req_family == AF_UNSPEC && count <= 0) {
		count = dns_query_type(node, DNS_TYPE_AAAA, nss, ns_count, addrs, &rcode,
				       canon_out, canon_sz, resolver);
		any_reply |= count >= 0;
	}
	if (count < 0)
		count = 0;

	if (count > 1 && !strcasecmp(node, "api.steampowered.com") && lunet_vfs_is_steam())
		prefer_steam_api(addrs, count);
	if (count > 0 && canon_out && canon_sz > 0 && !canon_out[0])
		snprintf(canon_out, canon_sz, "%s", node);

	if (count == 0 && gai_err_out) {
		if (!any_reply)
			*gai_err_out = EAI_AGAIN;
		else if (rcode == 3)
			*gai_err_out = EAI_NONAME;
		else
			*gai_err_out = EAI_NODATA;
	}
	return count;
}

int getaddrinfo(const char *node, const char *service,
		const struct addrinfo *hints, struct addrinfo **res)
{
	pthread_once(&g_dns_init_once, dns_init_once);
	if (!r_getaddrinfo)
		return EAI_SYSTEM;

	char num_svc[32];
	const char *use_svc = service;
	bool svc_numeric = false;
	if (lunet_vfs_is_active() && service && service[0]) {
		int st = hints ? hints->ai_socktype : 0;
		if (resolve_service_port(service, st, num_svc, sizeof(num_svc))) {
			use_svc = num_svc;
			svc_numeric = true;
		}
	}

	bool node_numeric = (node && node[0] &&
			     ((hints && (hints->ai_flags & AI_NUMERICHOST)) ||
			      is_numeric_ip(node, NULL)));

	if (!lunet_vfs_is_active() || !node || !node[0] || node_numeric) {
		bool clear_addrconfig = lunet_vfs_is_active() && hints &&
					(hints->ai_flags & AI_ADDRCONFIG) &&
					(node_numeric || !node || !node[0]);
		if (svc_numeric || clear_addrconfig) {
			struct addrinfo nh;
			memset(&nh, 0, sizeof(nh));
			if (hints)
				nh = *hints;
			if (svc_numeric)
				nh.ai_flags |= AI_NUMERICSERV;
			if (clear_addrconfig)
				nh.ai_flags &= ~AI_ADDRCONFIG;
			return r_getaddrinfo(node, use_svc, &nh, res);
		}
		return r_getaddrinfo(node, use_svc, hints, res);
	}

	int req_family = hints ? hints->ai_family : AF_UNSPEC;
	if (req_family != AF_UNSPEC && req_family != AF_INET && req_family != AF_INET6)
		return EAI_FAMILY;

	struct dns_addr addrs[DNS_MAX_ADDRS];
	char canon_name[256];
	int gai_err = EAI_NONAME;
	int n = resolve_host_vfs(node, req_family, addrs, &gai_err, canon_name, sizeof(canon_name));
	if (n <= 0)
		return gai_err;

	struct addrinfo *head = NULL;
	struct addrinfo *tail = NULL;
	for (int i = 0; i < n; i++) {
		struct addrinfo nh;
		memset(&nh, 0, sizeof(nh));
		if (hints)
			nh = *hints;
		nh.ai_family = addrs[i].family;
		nh.ai_flags = (nh.ai_flags & ~(AI_CANONNAME | AI_ADDRCONFIG)) | AI_NUMERICHOST;
		if (svc_numeric)
			nh.ai_flags |= AI_NUMERICSERV;

		struct addrinfo *part = NULL;
		int rc = r_getaddrinfo(addrs[i].ip, use_svc, &nh, &part);
		if (rc != 0 || !part)
			continue;
		if (!head) {
			head = part;
			tail = part;
		} else {
			tail->ai_next = part;
		}
		while (tail->ai_next)
			tail = tail->ai_next;
	}
	if (!head)
		return EAI_NONAME;

	if (hints && (hints->ai_flags & AI_CANONNAME)) {
		const char *use_canon = canon_name[0] ? canon_name : node;
		char *dup = strdup(use_canon);
		if (!dup) {
			freeaddrinfo(head);
			return EAI_MEMORY;
		}
		free(head->ai_canonname);
		head->ai_canonname = dup;
	}

	*res = head;
	return 0;
}

struct hostent *gethostbyname(const char *name)
{
	pthread_once(&g_dns_init_once, dns_init_once);
	if (!r_gethostbyname)
		return NULL;
	if (!lunet_vfs_is_active() || !name || !name[0] || is_numeric_ip(name, NULL))
		return r_gethostbyname(name);
	struct dns_addr addrs[DNS_MAX_ADDRS];
	int gai_err = 0;
	int n = resolve_host_vfs(name, AF_INET, addrs, &gai_err, NULL, 0);
	if (n > 0)
		return r_gethostbyname(addrs[0].ip);
	h_errno = (gai_err == EAI_AGAIN) ? TRY_AGAIN : HOST_NOT_FOUND;
	return NULL;
}

struct hostent *gethostbyname2(const char *name, int af)
{
	pthread_once(&g_dns_init_once, dns_init_once);
	if (!r_gethostbyname2)
		return NULL;
	if (!lunet_vfs_is_active() || !name || !name[0] || is_numeric_ip(name, NULL))
		return r_gethostbyname2(name, af);
	struct dns_addr addrs[DNS_MAX_ADDRS];
	int gai_err = 0;
	int n = resolve_host_vfs(name, af, addrs, &gai_err, NULL, 0);
	if (n > 0)
		return r_gethostbyname2(addrs[0].ip, af);
	h_errno = (gai_err == EAI_AGAIN) ? TRY_AGAIN : HOST_NOT_FOUND;
	return NULL;
}

int gethostbyname_r(const char *name, struct hostent *ret, char *buf, size_t buflen,
		    struct hostent **result, int *h_errnop)
{
	pthread_once(&g_dns_init_once, dns_init_once);
	if (!r_gethostbyname_r)
		return ENOSYS;
	if (!lunet_vfs_is_active() || !name || !name[0] || is_numeric_ip(name, NULL))
		return r_gethostbyname_r(name, ret, buf, buflen, result, h_errnop);
	struct dns_addr addrs[DNS_MAX_ADDRS];
	int gai_err = 0;
	int n = resolve_host_vfs(name, AF_INET, addrs, &gai_err, NULL, 0);
	if (n > 0)
		return r_gethostbyname_r(addrs[0].ip, ret, buf, buflen, result, h_errnop);
	if (result)
		*result = NULL;
	if (h_errnop)
		*h_errnop = (gai_err == EAI_AGAIN) ? TRY_AGAIN : HOST_NOT_FOUND;
	return ENOENT;
}

int gethostbyname2_r(const char *name, int af, struct hostent *ret, char *buf, size_t buflen,
		     struct hostent **result, int *h_errnop)
{
	pthread_once(&g_dns_init_once, dns_init_once);
	if (!r_gethostbyname2_r)
		return ENOSYS;
	if (!lunet_vfs_is_active() || !name || !name[0] || is_numeric_ip(name, NULL))
		return r_gethostbyname2_r(name, af, ret, buf, buflen, result, h_errnop);
	struct dns_addr addrs[DNS_MAX_ADDRS];
	int gai_err = 0;
	int n = resolve_host_vfs(name, af, addrs, &gai_err, NULL, 0);
	if (n > 0)
		return r_gethostbyname2_r(addrs[0].ip, af, ret, buf, buflen, result, h_errnop);
	if (result)
		*result = NULL;
	if (h_errnop)
		*h_errnop = (gai_err == EAI_AGAIN) ? TRY_AGAIN : HOST_NOT_FOUND;
	return ENOENT;
}
