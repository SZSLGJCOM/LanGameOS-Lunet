/* Verify the FEX graphics ABI without opening a display or creating a GPU device. */
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>

int main(int argc, char **argv) {
    if (argc != 3) return 1;
    void *vk = dlopen(argv[1], RTLD_NOW);
    if (!vk) {
        fprintf(stderr, "%s\n", dlerror());
        return 2;
    }
    int (*version)(uint32_t *) = dlsym(vk, "vkEnumerateInstanceVersion");
    uint32_t value = 0;
    if (!version || version(&value) || value < (1u << 22)) return 3;
    printf("Vulkan loader %u.%u.%u\n", value >> 22, (value >> 12) & 1023, value & 4095);

    void *gl = dlopen(argv[2], RTLD_NOW);
    if (!gl) {
        fprintf(stderr, "%s\n", dlerror());
        return 4;
    }
    void (*(*proc)(const unsigned char *))(void) = dlsym(gl, "glXGetProcAddress");
    if (!proc || !proc((const unsigned char *)"glGetString")) return 5;
    puts("OpenGL symbol OK");
    return 0;
}
