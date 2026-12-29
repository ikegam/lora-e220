/* Lets tncattach run without real root: only the queue length, which a user namespace can't set, is skipped. */
#define _GNU_SOURCE
#include <dlfcn.h>
#include <stdarg.h>
#include <linux/sockios.h>
int ioctl(int fd, unsigned long r, ...) { va_list a; va_start(a, r); void *p = va_arg(a, void *); va_end(a);
  if (r == SIOCSIFTXQLEN) return 0;
  return ((int (*)(int, unsigned long, ...))dlsym(RTLD_NEXT, "ioctl"))(fd, r, p); }
