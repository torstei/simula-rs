#include <stdio.h>
#include <stdlib.h>
#include <string.h>

long add3 (long a, long b, long c) { return a + b + c; }
double scale (double x, long k) { return x * k; }
char shout (char c) { return c >= 'a' && c <= 'z' ? c - 32 : c; }
char both (char a, char b) { return a && b; }
long clen (char *s) { return (long) strlen (s); }
long count_in (char *t, long len, char c)
{
  long n = 0;
  for (long i = 0; i < len; i++)
    n += t[i] == c;
  return n;
}
void upcase_in_place (char *t, long len)
{
  for (long i = 0; i < len; i++)
    if (t[i] >= 'a' && t[i] <= 'z')
      t[i] -= 32;
}
char *greeting (long k)
{
  static char buf[64];
  snprintf (buf, sizeof buf, "greeting number %ld", k);
  return buf;
}
long sum_array (long *a, long n)
{
  long s = 0;
  for (long i = 0; i < n; i++)
    s += a[i];
  return s;
}
void double_array (double *a, long n)
{
  for (long i = 0; i < n; i++)
    a[i] *= 2;
}
void swap_longs (long *x, long *y) { long t = *x; *x = *y; *y = t; }
void set_real (double *x, double v) { *x = v; }
void say (char *s) { printf ("C says: %s\n", s); fflush (stdout); }
