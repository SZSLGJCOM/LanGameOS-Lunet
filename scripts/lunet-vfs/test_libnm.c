/* Minimal local-scope libnm for the host tests. No system bus or daemon needed. */
#include <assert.h>
#include <stdint.h>

void *nm_client_new_finish(void *result, void **error)
{
	if (!result && error)
		*error = (void *)"init failed";
	return result;
}

int nm_client_get_nm_running(int *state) { return *state; }
void g_object_unref(int *state) { *state = -1; }
uint32_t nm_client_error_quark(void) { return 21; }

void g_set_error_literal(void **error, uint32_t domain, int code, const char *message)
{
	assert(domain == 21 && code == 1 && message);
	if (error)
		*error = (void *)"no manager";
}
