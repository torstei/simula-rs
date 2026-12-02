/* simrt.c -- run-time system for compiled Simula.
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory.  */

#define _GNU_SOURCE		/* F_OFD_SETLK */
#include "simrt-int.h"
#include "cim-callback.h"

#include <errno.h>
#include <fcntl.h>
#include <inttypes.h>
#include <pwd.h>
#include <stdarg.h>
#include <stdio.h>
#include <sys/syscall.h>
#include <pthread.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include <sys/file.h>
#include <sys/mman.h>
#include <sys/stat.h>
#include <sys/uio.h>
#include <sys/utsname.h>
#include <time.h>
#include <unistd.h>

#define IMAGE_LENGTH 80
#define NUMBUF 400

/* ---- Errors ----------------------------------------------------------- */

static const char *program_name = "simula";

__thread struct sim_pos sim_pos;


/* Starts a diagnostic of the given kind, naming the source line being
   executed when there is one.  */
static void
report (const char *kind)
{
  fflush (stdout);
  if (sim_pos.source && sim_pos.line)
    fprintf (stderr, "%s:%" PRIu32 ": %s: ", sim_pos.source, sim_pos.line, kind);
  else
    fprintf (stderr, "%s: %s: ", program_name, kind);
}

/* Ends the run.  A runtime on a thread other than the process's main one
   keeps the message and ends only its thread, for whoever started it to read;
   anything else ends the process.  */
static void __attribute__ ((noreturn))
fail (const char *kind, const char *msg)
{
  struct sim_runtime *rt = sim_rt;
  char buf[sizeof rt->error];
  if (sim_pos.source && sim_pos.line)
    snprintf (buf, sizeof buf, "%s:%" PRIu32 ": %s: %s", sim_pos.source, sim_pos.line, kind, msg);
  else
    snprintf (buf, sizeof buf, "%s: %s: %s", program_name, kind, msg);
  if (rt && syscall (SYS_gettid) != getpid ())
    {
      memcpy (rt->error, buf, sizeof buf);
      __atomic_store_n (&rt->failed, true, __ATOMIC_RELEASE);
      pthread_exit (NULL);
    }
  fflush (stdout);
  fprintf (stderr, "%s\n", buf);
  exit (1);
}

void
sim_error (const char *fmt, ...)
{
  va_list ap;
  char msg[256];
  va_start (ap, fmt);
  vsnprintf (msg, sizeof msg, fmt, ap);
  va_end (ap);
  fail ("run-time error", msg);
}

void
sim_warning (const char *fmt, ...)
{
  va_list ap;
  report ("warning");
  va_start (ap, fmt);
  vfprintf (stderr, fmt, ap);
  va_end (ap);
  fputc ('\n', stderr);
}

void
sim_user_error (sim_text t)
{
  char msg[256] = "";
  if (t.obj)
    {
      size_t n = t.length < sizeof msg - 1 ? t.length : sizeof msg - 1;
      memcpy (msg, t.obj->chars + t.start, n);
      msg[n] = 0;
    }
  fail ("error", msg);
}

/* ---- Memory ---------------------------------------------------------- */

void *
sim_alloc (size_t size, const uint32_t *ref_offsets)
{
  return sim_gc_alloc (size, ref_offsets ? SIM_GC_REFS : SIM_GC_PLAIN, ref_offsets);
}

/* ---- Objects and classes ------------------------------------------- */

static void component_start (sim_object *x, struct sim_system *sys);

sim_object *
sim_new (const sim_class *cls)
{
  sim_object *o = sim_gc_alloc (cls->size, SIM_GC_OBJECT, cls->ref_offsets);
  o->cls = cls;
  o->state = SIM_ATTACHED;
  return o;
}

void
sim_run_bodies (sim_object *obj, void *sys)
{
  if (obj->cls->may_detach)
    {
      component_start (obj, sys);
      return;
    }
  obj->cls->bodies[0] (obj);
  obj->state = SIM_TERMINATED;
}

void
sim_inner (sim_object *obj, uint32_t level)
{
  if (obj->cls->depth > level)
    obj->cls->bodies[level] (obj);
}

sim_object *
sim_chk (void *x)
{
  if (!x)
    sim_error ("remote access through none");
  return x;
}

bool
sim_in (const void *x, const sim_class *c)
{
  const sim_object *o = x;
  return o && o->cls->depth >= c->depth && o->cls->chain[c->depth - 1] == c;
}

bool
sim_is (const void *x, const sim_class *c)
{
  const sim_object *o = x;
  return o && o->cls == c;
}

sim_object *
sim_qua (void *x, const sim_class *c)
{
  sim_object *o = x;
  if (o && !sim_in (o, c))
    sim_error ("an object of class %s is not qualified by %s",
	       o->cls->name, c->name);
  return o;
}

void (*sim_virtual (void *x, uint32_t slot)) (void)
{
  sim_object *o = sim_chk (x);
  void (*f) (void) = o->cls->vtable[slot];
  if (!f)
    sim_error ("a virtual quantity of class %s has no match", o->cls->name);
  return f;
}

/* ---- Arrays ------------------------------------------------------------- */

sim_array *
sim_array_new (uint32_t elem_size, uint32_t kind, uint32_t dims,
	       const sim_int *bounds)
{
  sim_int count = 1;
  for (uint32_t d = 0; d < dims; d++)
    {
      sim_int lo = bounds[2 * d], hi = bounds[2 * d + 1];
      if (hi < lo - 1)
	sim_error ("array bounds %" PRId64 ":%" PRId64 " in dimension %u",
		   lo, hi, d + 1);
      count *= hi - lo + 1;
    }
  size_t head = sizeof (sim_array) + 2 * dims * sizeof (sim_int);
  head = (head + 15) & ~(size_t) 15;
  sim_array *a = sim_gc_alloc (head + (size_t) count * elem_size, SIM_GC_ARRAY, NULL);
  a->dims = dims;
  a->elem_size = elem_size;
  a->kind = kind;
  a->count = count;
  a->data = (char *) a + head;
  memcpy (a->bounds, bounds, 2 * dims * sizeof (sim_int));
  if (kind == SIM_ELEM_TEXT)
    for (sim_int i = 0; i < count; i++)
      ((sim_text *) a->data)[i] = SIM_NOTEXT;
  return a;
}

sim_array *
sim_array_copy (const sim_array *a)
{
  if (!a)
    return NULL;
  sim_array *b = sim_array_new (a->elem_size, a->kind, a->dims, a->bounds);
  memcpy (b->data, a->data, (size_t) a->count * a->elem_size);
  return b;
}

static sim_array *
chk_array (sim_array *a, uint32_t n)
{
  if (!a)
    sim_error ("array is none");
  if (a->dims != n)
    sim_error ("array of %u dimension(s) used with %u subscript(s)",
	       a->dims, n);
  return a;
}

static sim_int
offset (const sim_array *a, uint32_t d, sim_int i)
{
  sim_int lo = a->bounds[2 * d], hi = a->bounds[2 * d + 1];
  if (i < lo || i > hi)
    sim_error ("index %" PRId64 " outside bounds %" PRId64 ":%" PRId64,
	       i, lo, hi);
  return i - lo;
}

void *
sim_elem1 (sim_array *a, sim_int i)
{
  chk_array (a, 1);
  return a->data + offset (a, 0, i) * a->elem_size;
}

void *
sim_elem2 (sim_array *a, sim_int i, sim_int j)
{
  chk_array (a, 2);
  sim_int n2 = a->bounds[3] - a->bounds[2] + 1;
  return a->data + (offset (a, 0, i) * n2 + offset (a, 1, j)) * a->elem_size;
}

void *
sim_elemn (sim_array *a, uint32_t n, const sim_int *index)
{
  chk_array (a, n);
  sim_int k = 0;
  for (uint32_t d = 0; d < n; d++)
    k = k * (a->bounds[2 * d + 1] - a->bounds[2 * d] + 1)
      + offset (a, d, index[d]);
  return a->data + k * a->elem_size;
}

static uint32_t
dimension (const sim_array *a, sim_int k)
{
  if (!a)
    sim_error ("array is none");
  if (k < 1 || k > a->dims)
    sim_error ("array has no dimension %" PRId64, k);
  return (uint32_t) k - 1;
}

sim_int
sim_lowerbound (const sim_array *a, sim_int k)
{
  uint32_t d = dimension (a, k);
  return a->bounds[2 * d];
}

sim_int
sim_upperbound (const sim_array *a, sim_int k)
{
  uint32_t d = dimension (a, k);
  return a->bounds[2 * d + 1];
}

/* ---- Text --------------------------------------------------------------- */

static sim_text
new_text (sim_int n)
{
  sim_textobj *obj;
  if (n <= 0)
    return SIM_NOTEXT;
  obj = sim_alloc (sizeof (sim_textobj) + n, NULL);
  obj->size = n;
  obj->konst = false;
  obj->chars = (sim_char *) (obj + 1);
  return (sim_text) { obj, 0, (uint32_t) n, 0 };
}

static sim_char *
chars (sim_text t)
{
  return t.obj ? t.obj->chars + t.start : NULL;
}

static void
writable (const sim_text *t, const char *who)
{
  if (!t->obj)
    sim_error ("%s: notext", who);
  if (t->obj->konst)
    sim_error ("%s: constant text object", who);
}

sim_text
sim_blanks (sim_int n)
{
  sim_text t;
  if (n < 0)
    sim_error ("blanks: negative length %lld", (long long) n);
  t = new_text (n);
  if (n > 0)
    memset (chars (t), ' ', n);
  return t;
}

sim_text
sim_copy (sim_text t)
{
  sim_text r = new_text (t.length);
  if (t.length > 0)
    memcpy (chars (r), chars (t), t.length);
  return r;
}

sim_text
sim_concat (sim_text a, sim_text b)
{
  sim_text r = new_text ((sim_int) a.length + b.length);
  if (a.length > 0)
    memcpy (chars (r), chars (a), a.length);
  if (b.length > 0)
    memcpy (chars (r) + a.length, chars (b), b.length);
  return r;
}

void
sim_textassign (sim_text to, sim_text from)
{
  if (to.length == 0 && from.length == 0)
    return;
  writable (&to, "text value assignment");
  if (from.length > to.length)
    sim_error ("text value assignment: the value is longer than the text");
  if (from.length > 0)
    memmove (chars (to), chars (from), from.length);
  memset (chars (to) + from.length, ' ', to.length - from.length);
}

int
sim_textcmp (sim_text a, sim_text b)
{
  uint32_t n = a.length < b.length ? a.length : b.length;
  int c = n > 0 ? memcmp (chars (a), chars (b), n) : 0;
  if (c != 0)
    return c;
  return (a.length > b.length) - (a.length < b.length);
}

bool
sim_textsame (sim_text a, sim_text b)
{
  if (a.length == 0 && b.length == 0)
    return true;
  return a.obj == b.obj && a.start == b.start && a.length == b.length;
}

sim_text
sim_upcase (sim_text t)
{
  for (uint32_t i = 0; i < t.length; i++)
    {
      sim_char c = chars (t)[i];
      if (c >= 'a' && c <= 'z')
	chars (t)[i] = c - 'a' + 'A';
    }
  t.off = 0;
  return t;
}

sim_text
sim_lowcase (sim_text t)
{
  for (uint32_t i = 0; i < t.length; i++)
    {
      sim_char c = chars (t)[i];
      if (c >= 'A' && c <= 'Z')
	chars (t)[i] = c - 'A' + 'a';
    }
  t.off = 0;
  return t;
}

sim_int sim_t_length (sim_text t) { return t.length; }
sim_int sim_t_pos (sim_text t) { return t.off + 1; }
sim_int sim_t_start (sim_text t) { return t.start + 1; }
bool sim_t_more (sim_text t) { return t.off < t.length; }
bool sim_t_constant (sim_text t) { return !t.obj || t.obj->konst; }

sim_text
sim_t_main (sim_text t)
{
  if (!t.obj)
    return SIM_NOTEXT;
  return (sim_text) { t.obj, 0, t.obj->size, 0 };
}

sim_text
sim_t_sub (sim_text t, sim_int i, sim_int n)
{
  if (i < 1 || n < 0 || i + n - 1 > (sim_int) t.length)
    sim_error ("sub: (%lld, %lld) is outside a text of length %u",
	       (long long) i, (long long) n, t.length);
  if (n == 0)
    return SIM_NOTEXT;
  return (sim_text) { t.obj, t.start + (uint32_t) i - 1, (uint32_t) n, 0 };
}

sim_text
sim_t_strip (sim_text t)
{
  uint32_t n = t.length;
  while (n > 0 && chars (t)[n - 1] == ' ')
    n--;
  if (n == 0)
    return SIM_NOTEXT;
  return (sim_text) { t.obj, t.start, n, 0 };
}

void
sim_t_setpos (sim_text *t, sim_int i)
{
  t->off = (i < 1 || i > (sim_int) t->length + 1) ? t->length : (uint32_t) i - 1;
}

sim_char
sim_t_getchar (sim_text *t)
{
  if (t->off >= t->length)
    sim_error ("getchar: pos is past the end of the text");
  return chars (*t)[t->off++];
}

void
sim_t_putchar (sim_text *t, sim_char c)
{
  writable (t, "putchar");
  if (t->off >= t->length)
    sim_error ("putchar: pos is past the end of the text");
  chars (*t)[t->off++] = c;
}

/* Right-justifies s in t, or fills t with asterisks if it does not fit, as
   when s is NULL.  */
static void
put_right (sim_text *t, const char *s, const char *who)
{
  size_t l = s ? strlen (s) : SIZE_MAX;
  writable (t, who);
  if (l <= t->length)
    {
      memset (chars (*t), ' ', t->length - l);
      memcpy (chars (*t) + t->length - l, s, l);
    }
  else
    {
      sim_warning ("%s: text object too short", who);
      memset (chars (*t), '*', t->length);
    }
  t->off = t->length;
}

static void
fmt_int (char *buf, sim_int i)
{
  snprintf (buf, NUMBUF, "%lld", (long long) i);
}

/* The characters editing and de-editing use for the power of ten and the
   decimal mark (9.2).  */
static sim_char lowten_char = '&';
static sim_char decimal_mark = '.';

sim_char
sim_lowten (sim_char c)
{
  sim_char old = lowten_char;
  if ((c >= '0' && c <= '9') || c == '+' || c == '-' || c == '.' || c == ','
      || c < 32 || c >= 127)
    sim_error ("lowten: illegal character");
  lowten_char = c;
  return old;
}

sim_char
sim_decimalmark (sim_char c)
{
  sim_char old = decimal_mark;
  if (c != '.' && c != ',')
    sim_error ("decimalmark: illegal character");
  decimal_mark = c;
  return old;
}

/* Puts the current decimal mark in place of the '.' C formatted.  */
static void
use_decimal_mark (char *cs)
{
  char *p = strchr (cs, '.');
  if (p)
    *p = decimal_mark;
}

/* Removes a minus sign from a number that prints as zero.  */
static void
drop_negative_zero (char *cs, char stop)
{
  if (cs[0] != '-')
    return;
  for (int i = 1; cs[i] && cs[i] != stop; i++)
    if (cs[i] != '0' && cs[i] != '.')
      return;
  memmove (cs, cs + 1, strlen (cs));
}

static void
fmt_fix (char *cs, sim_real r, sim_int n, const char *who)
{
  if (n < 0)
    sim_error ("%s: negative number of digits", who);
  if (n > 100)
    sim_error ("%s: too many digits", who);
  snprintf (cs, NUMBUF, "%.*f", (int) n, r);
  if (!isfinite (r))
    sim_error ("%s: illegal real number", who);
  drop_negative_zero (cs, '\0');
  use_decimal_mark (cs);
}

/* d.ddd&+eee with n significant digits, as cim prints it.  */
static void
fmt_real (char *cs, sim_real r, sim_int n, const char *who)
{
  char *e;
  size_t elen;
  if (n < 0)
    sim_error ("%s: negative number of digits", who);
  if (n > 100)
    sim_error ("%s: too many digits", who);
  snprintf (cs, NUMBUF, "%.*e", n > 0 ? (int) n - 1 : 0, r);
  if (!isfinite (r))
    sim_error ("%s: illegal real number", who);
  if (n == 0)
    {
      /* No mantissa digits: only the exponent remains.  */
      int i = cs[0] == '-' ? 1 : 0;
      memmove (cs + i, cs + i + 1, strlen (cs + i));
    }
  drop_negative_zero (cs, 'e');
  use_decimal_mark (cs);
  e = strchr (cs, 'e');
  *e = lowten_char;
  /* Exponents get at least three digits.  */
  elen = strlen (e + 2);
  if (elen < 3)
    {
      memmove (e + 2 + (3 - elen), e + 2, elen + 1);
      memset (e + 2, '0', 3 - elen);
    }
}

/* putfrac's grouped item, in buf if it fits in size: the digits of
   i * 10**-n in groups of three either side of the decimal mark, which
   comes before the last n digits if n > 0.  */
static bool
fmt_frac (char *buf, size_t size, sim_int i, sim_int n)
{
  char d[24];
  uint64_t m = i < 0 ? -(uint64_t) i : (uint64_t) i;
  int64_t nd, total, whole, frac, len, k;
  char *p = buf;
  if (m == 0 && n < 0)
    n = 0;
  if (n > (int64_t) size || -n > (int64_t) size)
    return false;
  nd = snprintf (d, sizeof d, "%" PRIu64, m);
  frac = n > 0 ? n : 0;
  total = n > 0 ? (nd > n ? nd : n) : nd - n;
  whole = total - frac;
  len = (i < 0) + total + (whole > 0 ? (whole - 1) / 3 : 0) + (frac > 0 ? 1 + (frac - 1) / 3 : 0);
  if (len >= (int64_t) size)
    return false;
  if (i < 0)
    *p++ = '-';
  for (k = 0; k < total; k++)
    {
      if (k == whole)
	*p++ = decimal_mark;
      else if ((k > 0 && k < whole && (whole - k) % 3 == 0) || (k > whole && (k - whole) % 3 == 0))
	*p++ = ' ';
      if (n > 0)
	*p++ = k < total - nd ? '0' : d[k - (total - nd)];
      else
	*p++ = k < nd ? d[k] : '0';
    }
  *p = '\0';
  return true;
}

void
sim_t_putfrac (sim_text *t, sim_int i, sim_int n)
{
  char *buf;
  writable (t, "putfrac");
  buf = malloc ((size_t) t->length + 2);
  if (!buf)
    sim_error ("out of memory");
  put_right (t, fmt_frac (buf, (size_t) t->length + 2, i, n) ? buf : NULL, "putfrac");
  free (buf);
}

void
sim_t_putint (sim_text *t, sim_int i)
{
  char buf[NUMBUF];
  fmt_int (buf, i);
  put_right (t, buf, "putint");
}

void
sim_t_putfix (sim_text *t, sim_real r, sim_int n)
{
  char buf[NUMBUF];
  fmt_fix (buf, r, n, "putfix");
  put_right (t, buf, "putfix");
}

void
sim_t_putreal (sim_text *t, sim_real r, sim_int n)
{
  char buf[NUMBUF];
  fmt_real (buf, r, n, "putreal");
  put_right (t, buf, "putreal");
}

/* Scans an integer or real item from s[*i..n); returns false if none.  */
static bool
scan_number (const sim_char *s, uint32_t n, uint32_t *i, bool real,
	     sim_int *iv, sim_real *rv)
{
  char buf[NUMBUF];
  size_t k = 0;
  bool digits = false;
  while (*i < n && (s[*i] == ' ' || s[*i] == '\t'))
    (*i)++;
  if (*i < n && (s[*i] == '+' || s[*i] == '-'))
    buf[k++] = s[(*i)++];
  while (*i < n && s[*i] == ' ')
    (*i)++;
  while (*i < n && s[*i] >= '0' && s[*i] <= '9' && k < NUMBUF - 8)
    {
      buf[k++] = s[(*i)++];
      digits = true;
    }
  if (real)
    {
      if (*i < n && s[*i] == decimal_mark && k < NUMBUF - 8)
	{
	  buf[k++] = '.';
	  (*i)++;
	  while (*i < n && s[*i] >= '0' && s[*i] <= '9' && k < NUMBUF - 8)
	    {
	      buf[k++] = s[(*i)++];
	      digits = true;
	    }
	}
      if (*i < n && s[*i] == lowten_char)
	{
	  if (!digits)
	    buf[k++] = '1', digits = true;
	  buf[k++] = 'e';
	  (*i)++;
	  if (*i < n && s[*i] == lowten_char)
	    (*i)++;
	  if (*i < n && (s[*i] == '+' || s[*i] == '-'))
	    buf[k++] = s[(*i)++];
	  while (*i < n && s[*i] >= '0' && s[*i] <= '9' && k < NUMBUF - 2)
	    buf[k++] = s[(*i)++];
	}
    }
  buf[k] = '\0';
  if (!digits)
    return false;
  if (real)
    *rv = strtod (buf, NULL);
  else
    *iv = strtoll (buf, NULL, 10);
  return true;
}

/* Scans a grouped item from s[*i..n): blanks, a sign, blanks, and groups of
   digits single blanks apart, with the decimal mark between two groups or
   before the first.  Its value is that of the digits alone.  */
static bool
scan_frac (const sim_char *s, uint32_t n, uint32_t *i, sim_int *v, const char *who)
{
#define DIGIT_AT(j) ((j) < n && s[j] >= '0' && s[j] <= '9')
#define MARK_AT(j) ((j) < n && s[j] == decimal_mark)
  uint32_t k = *i;
  uint64_t m = 0;
  bool neg = false, mark = false;
  while (k < n && (s[k] == ' ' || s[k] == '\t'))
    k++;
  if (k < n && (s[k] == '+' || s[k] == '-'))
    neg = s[k++] == '-';
  while (k < n && (s[k] == ' ' || s[k] == '\t'))
    k++;
  if (MARK_AT (k) && DIGIT_AT (k + 1))
    {
      mark = true;
      k++;
    }
  if (!DIGIT_AT (k))
    return false;
  for (;;)
    {
      while (DIGIT_AT (k))
	{
	  unsigned dig = s[k++] - '0';
	  if (m > ((uint64_t) INT64_MAX - dig) / 10)
	    sim_error ("%s: the number is too large", who);
	  m = m * 10 + dig;
	}
      *i = k;
      if (k < n && s[k] == ' ' && DIGIT_AT (k + 1))
	k++;
      else if (!mark && MARK_AT (k) && DIGIT_AT (k + 1))
	{
	  mark = true;
	  k++;
	}
      else
	break;
    }
  *v = neg ? -(sim_int) m : (sim_int) m;
  return true;
#undef DIGIT_AT
#undef MARK_AT
}

sim_int
sim_t_getfrac (sim_text *t)
{
  uint32_t i = 0;
  sim_int v = 0;
  if (!scan_frac (chars (*t), t->length, &i, &v, "getfrac"))
    sim_error ("getfrac: no grouped item found");
  t->off = i;
  return v;
}

sim_int
sim_t_getint (sim_text *t)
{
  uint32_t i = 0;
  sim_int v = 0;
  if (!scan_number (chars (*t), t->length, &i, false, &v, NULL))
    sim_error ("getint: no integer item found");
  t->off = i;
  return v;
}

sim_real
sim_t_getreal (sim_text *t)
{
  uint32_t i = 0;
  sim_real v = 0;
  if (!scan_number (chars (*t), t->length, &i, true, NULL, &v))
    sim_error ("getreal: no real item found");
  t->off = i;
  return v;
}

/* ---- Files ------------------------------------------------------------- */

/* The file classes of the environment (environment.sim) keep an image, a
   text whose pos is the file's position, and a handle to one of these.  */
typedef struct sim_file
{
  FILE *fp;			/* none for a directfile, which uses fd alone */
  int fd;
  sim_int kind;
  bool endfile;
  bool std;			/* stdin or stdout, never closed */
  char *path;			/* for purge */
  /* A printfile's: the line the next image goes on, which may be past
     the last, and the page.  */
  sim_int line, lines, spacing, page;
  /* A directfile's: the length of an image with its line end, the location
     of the next image, the highest location, and the lowest outimage may
     write to.  */
  sim_int reclen, loc, maxloc, minwrite;
  bool readonly, writeonly, locked;
} sim_file;

/* The access modes, kept in one integer by the file object: two bits each,
   0 leaving a mode at the default for the file's kind.  */
enum access
{
  SHARED,			/* 1 shared, 2 noshared */
  APPEND,			/* 1 append, 2 noappend */
  CREATE,			/* 1 create, 2 nocreate, 3 anycreate */
  READWRITE,			/* 1 readonly, 2 writeonly, 3 readwrite */
  REWIND,			/* 1 rewind, 2 norewind */
  PURGE,			/* 1 purge, 2 nopurge */
  BYTESIZE			/* 1 bytesize:8, 2 bytesize:0, the same */
};

#define KIND(k) (1u << (k))
#define IN_KINDS (KIND (SIM_INFILE) | KIND (SIM_INBYTEFILE))
#define OUT_KINDS (KIND (SIM_OUTFILE) | KIND (SIM_PRINTFILE) | KIND (SIM_OUTBYTEFILE))
#define DIRECT_KINDS (KIND (SIM_DIRECTFILE) | KIND (SIM_DIRECTBYTEFILE))
#define BYTE_KINDS (KIND (SIM_INBYTEFILE) | KIND (SIM_OUTBYTEFILE) | KIND (SIM_DIRECTBYTEFILE))
#define ALL_KINDS (KIND (SIM_FILE) | IN_KINDS | OUT_KINDS | DIRECT_KINDS)

static const struct
{
  const char *name;
  enum access access;
  int value;
  unsigned kinds;		/* those the mode is recognised for */
} access_modes[] = {
  {"SHARED", SHARED, 1, ALL_KINDS},
  {"NOSHARED", SHARED, 2, ALL_KINDS},
  {"APPEND", APPEND, 1, OUT_KINDS | DIRECT_KINDS},
  {"NOAPPEND", APPEND, 2, OUT_KINDS | DIRECT_KINDS},
  {"CREATE", CREATE, 1, OUT_KINDS | DIRECT_KINDS},
  {"NOCREATE", CREATE, 2, OUT_KINDS | DIRECT_KINDS},
  {"ANYCREATE", CREATE, 3, OUT_KINDS | DIRECT_KINDS},
  {"READONLY", READWRITE, 1, DIRECT_KINDS},
  {"WRITEONLY", READWRITE, 2, DIRECT_KINDS},
  {"READWRITE", READWRITE, 3, DIRECT_KINDS},
  /* A file opened by name starts at its beginning, so rewinding is a
     matter for tapes, and recognised without effect.  */
  {"REWIND", REWIND, 1, IN_KINDS | OUT_KINDS},
  {"NOREWIND", REWIND, 2, IN_KINDS | OUT_KINDS},
  {"PURGE", PURGE, 1, ALL_KINDS},
  {"NOPURGE", PURGE, 2, ALL_KINDS},
  /* Bytes are octets, the default size.  */
  {"BYTESIZE:8", BYTESIZE, 1, BYTE_KINDS},
  {"BYTESIZE:0", BYTESIZE, 2, BYTE_KINDS},
};

static bool
direct_kind (sim_int kind)
{
  return kind == SIM_DIRECTFILE || kind == SIM_DIRECTBYTEFILE;
}

static int
access_mode (sim_int modes, enum access a)
{
  return (modes >> (2 * a)) & 3;
}

sim_int
sim_file_setaccess (sim_int modes, sim_int kind, sim_text mode)
{
  for (size_t i = 0; i < sizeof access_modes / sizeof access_modes[0]; i++)
    if (strlen (access_modes[i].name) == mode.length
	&& strncasecmp ((const char *) chars (mode), access_modes[i].name, mode.length) == 0
	&& (access_modes[i].kinds & KIND (kind)))
      {
	int shift = 2 * access_modes[i].access;
	return (modes & ~((sim_int) 3 << shift)) | ((sim_int) access_modes[i].value << shift);
      }
  return -1;
}

static sim_file *
file_of (sim_int h, const char *who)
{
  if (!h)
    sim_error ("%s: the file is not open", who);
  return (sim_file *) (intptr_t) h;
}

static sim_file *
new_file (FILE *fp, int fd, sim_int kind, bool std, char *path)
{
  sim_file *f = calloc (1, sizeof *f);
  if (!f)
    sim_error ("out of memory");
  f->fp = fp;
  f->fd = fd;
  f->kind = kind;
  f->std = std;
  f->path = path;
  f->line = 1;
  f->lines = INT64_MAX;
  f->spacing = 1;
  f->page = 1;
  return f;
}

sim_int
sim_file_std (sim_int kind)
{
  FILE *fp = kind == SIM_INFILE ? stdin : stdout;
  return (sim_int) (intptr_t) new_file (fp, fileno (fp), kind, true, NULL);
}

/* noshared keeps every other open of the file out, shared only noshared
   ones.  The locks are advisory, so only programs that lock are kept out;
   a file that cannot be locked at all is opened without.  */
static bool
lock_file (int fd, bool shared)
{
  return flock (fd, (shared ? LOCK_SH : LOCK_EX) | LOCK_NB) == 0 || errno != EWOULDBLOCK;
}

sim_int
sim_file_open (sim_text name, sim_int kind, sim_int modes, sim_int length)
{
  char *path = sim_text_cstr (name);
  bool in = kind == SIM_INFILE || kind == SIM_INBYTEFILE, direct = direct_kind (kind);
  bool append = !in && access_mode (modes, APPEND) == 1;
  int shared = access_mode (modes, SHARED);
  int create = access_mode (modes, CREATE);
  int readwrite = access_mode (modes, READWRITE);
  int flags;
  struct stat st;
  FILE *fp = NULL;
  sim_file *f;
  int fd;
  if (direct)
    flags = readwrite == 1 ? O_RDONLY : O_RDWR;
  else
    flags = in ? O_RDONLY : O_WRONLY | (append ? O_APPEND : 0);
  if (!in)
    switch (create ? create : direct ? 2 : 3)
      {
      case 1:
	flags |= O_CREAT | O_EXCL;
	break;
      case 3:
	flags |= O_CREAT;
	break;
      }
  fd = open (path, flags, 0666);
  if (fd < 0)
    {
      free (path);
      return 0;
    }
  /* An outfile is emptied only once locked, so as not to destroy what
     another program is writing.  */
  if (!lock_file (fd, shared ? shared == 1 : in)
      || fstat (fd, &st) != 0
      || (!in && !direct && !append && S_ISREG (st.st_mode) && ftruncate (fd, 0) != 0)
      || (!direct && !(fp = fdopen (fd, in ? "r" : append ? "a" : "w"))))
    {
      close (fd);
      free (path);
      return 0;
    }
  f = new_file (fp, fd, kind, false, path);
  if (direct)
    {
      f->reclen = length + 1;
      if (st.st_size % f->reclen)
	sim_error ("open: %s does not hold images of %lld characters", path, (long long) length);
      f->loc = 1;
      f->maxloc = (INT64_MAX - 1) / f->reclen;
      f->readonly = readwrite == 1;
      f->writeonly = readwrite == 2;
      f->minwrite = f->readonly ? INT64_MAX : append ? st.st_size / f->reclen + 1 : 1;
    }
  return (sim_int) (intptr_t) f;
}

bool
sim_file_close (sim_int h, sim_int modes)
{
  sim_file *f = file_of (h, "close");
  bool ok;
  if (direct_kind (f->kind))
    {
      if (f->locked)
	sim_file_unlock (h);
      ok = close (f->fd) == 0;
    }
  else
    ok = f->std ? fflush (f->fp) == 0 : fclose (f->fp) == 0;
  if (f->path && access_mode (modes, PURGE) == 1)
    unlink (f->path);
  free (f->path);
  free (f);
  return ok;
}

/* Secures what has been written: in the system, and on disk for a file
   there.  */
bool
sim_file_checkpoint (sim_int h)
{
  sim_file *f;
  struct stat st;
  if (!h)
    return false;
  f = file_of (h, "checkpoint");
  if (f->fp && fflush (f->fp) != 0)
    return false;
  return fstat (f->fd, &st) == 0 && (!S_ISREG (st.st_mode) || fsync (f->fd) == 0);
}

/* Directfiles: image i is reclen bytes at (i - 1) * reclen, its characters
   and a line end, read and written there directly, without buffering, so
   that what other programs write under lock is seen.  An image never
   written, or deleted, has a NUL for its line end.  */

static off_t
image_offset (sim_file *f, sim_int i)
{
  return (off_t) (i - 1) * f->reclen;
}

static sim_int
direct_lastloc (sim_file *f)
{
  struct stat st;
  if (fstat (f->fd, &st) != 0)
    sim_error ("lastloc: %s", strerror (errno));
  return st.st_size / f->reclen;
}

static bool
written (sim_file *f, sim_int i)
{
  char end = 0;
  if (pread (f->fd, &end, 1, image_offset (f, i) + f->reclen - 1) < 0)
    sim_error ("%s: %s", f->path, strerror (errno));
  return end == '\n';
}

static void
check_length (sim_file *f, sim_text *img, const char *who)
{
  if (img->length != f->reclen - 1)
    sim_error ("%s: the image has %" PRIu32 " characters, not %lld as at open",
	       who, img->length, (long long) (f->reclen - 1));
}

/* For writing n images or bytes at the location.  */
static void
check_write (sim_file *f, sim_int n, const char *who)
{
  if (f->loc > f->maxloc - n + 1)
    sim_error ("%s: file overflow", who);
  if (f->readonly)
    sim_error ("%s: the file is readonly", who);
  if (f->loc < f->minwrite)
    sim_error ("%s: location %lld is before the end of the file opened for append",
	       who, (long long) f->loc);
}

/* Past lastloc the image is the end of file character; an image not
   written is NULs, with pos past them, so that inchar skips it.  */
static void
direct_inimage (sim_file *f, sim_text *img)
{
  sim_char *c = chars (*img);
  check_length (f, img, "inimage");
  if (f->writeonly)
    sim_error ("inimage: the file is writeonly");
  img->off = 0;
  f->endfile = f->loc > direct_lastloc (f);
  if (f->endfile)
    {
      memset (c, ' ', img->length);
      if (img->length)
	c[0] = 25;
    }
  else
    {
      char end = 0;
      struct iovec v[2] = { {c, img->length}, {&end, 1} };
      ssize_t n = preadv (f->fd, v, 2, image_offset (f, f->loc));
      if (n < 0)
	sim_error ("inimage: %s", strerror (errno));
      if (n == f->reclen && end != '\n' && end != 0)
	sim_error ("inimage: %s does not hold images of %lld characters",
		   f->path, (long long) (f->reclen - 1));
      if (end != '\n')
	{
	  memset (c, 0, img->length);
	  img->off = img->length;
	}
    }
  f->loc++;
}

static void
direct_outimage (sim_file *f, sim_text *img)
{
  char end = '\n';
  struct iovec v[2] = { {chars (*img), img->length}, {&end, 1} };
  check_length (f, img, "outimage");
  check_write (f, 1, "outimage");
  if (pwritev (f->fd, v, 2, image_offset (f, f->loc)) != f->reclen)
    sim_error ("outimage: %s", strerror (errno));
  f->loc++;
  memset (chars (*img), ' ', img->length);
  img->off = 0;
}

void
sim_file_locate (sim_int h, sim_int i)
{
  sim_file *f = file_of (h, "locate");
  if (i < 1 || i > f->maxloc)
    sim_error ("locate: parameter %lld out of range", (long long) i);
  f->loc = i;
}

sim_int sim_file_location (sim_int h) { return h ? file_of (h, "location")->loc : 0; }
sim_int sim_file_lastloc (sim_int h) { return direct_lastloc (file_of (h, "lastloc")); }
sim_int sim_file_maxloc (sim_int h) { return file_of (h, "maxloc")->maxloc; }
bool sim_file_locked (sim_int h) { return h && file_of (h, "locked")->locked; }

/* Deleting the last image shortens the file to the last image still
   written, which lastloc then gives.  */
bool
sim_file_deleteimage (sim_int h)
{
  sim_file *f;
  sim_int last;
  if (!h)
    return false;
  f = file_of (h, "deleteimage");
  last = direct_lastloc (f);
  if (f->readonly || f->loc < f->minwrite || f->loc > last || !written (f, f->loc))
    return false;
  if (f->loc == last)
    {
      while (--last > 0 && !written (f, last))
	;
      if (ftruncate (f->fd, image_offset (f, last + 1)) != 0)
	sim_error ("deleteimage: %s", strerror (errno));
    }
  else
    {
      char *nuls = calloc (1, f->reclen);
      if (!nuls)
	sim_error ("out of memory");
      if (pwrite (f->fd, nuls, f->reclen, image_offset (f, f->loc)) != f->reclen)
	sim_error ("deleteimage: %s", strerror (errno));
      free (nuls);
    }
  f->loc++;
  return true;
}

/* An inbytefile's end of file is found by the inbyte that finds no byte,
   and gives 0.  A directbytefile's byte never written is 0, and there is
   none past lastloc.  */
sim_int
sim_file_inbyte (sim_int h)
{
  sim_file *f = file_of (h, "inbyte");
  int c;
  if (f->kind == SIM_DIRECTBYTEFILE)
    {
      unsigned char b = 0;
      if (f->writeonly)
	sim_error ("inbyte: the file is writeonly");
      if (f->loc > direct_lastloc (f))
	return 0;
      if (pread (f->fd, &b, 1, f->loc - 1) < 0)
	sim_error ("inbyte: %s", strerror (errno));
      f->loc++;
      return b;
    }
  if (f->endfile)
    sim_error ("inbyte: end of file");
  c = getc (f->fp);
  if (c == EOF)
    {
      f->endfile = true;
      return 0;
    }
  return c;
}

void
sim_file_outbyte (sim_int h, sim_int x)
{
  sim_file *f = file_of (h, "outbyte");
  unsigned char b = x;
  if (x < 0 || x > 255)
    sim_error ("outbyte: illegal byte value %lld", (long long) x);
  if (f->kind == SIM_DIRECTBYTEFILE)
    {
      check_write (f, 1, "outbyte");
      if (pwrite (f->fd, &b, 1, f->loc - 1) != 1)
	sim_error ("outbyte: %s", strerror (errno));
      f->loc++;
    }
  else if (putc (b, f->fp) == EOF)
    sim_error ("outbyte: %s", strerror (errno));
}

/* A directbytefile's intext fills t with the bytes up to lastloc, and gives
   the part filled.  */
sim_text
sim_file_inbytes (sim_int h, sim_text t)
{
  sim_file *f = file_of (h, "intext");
  sim_int n = direct_lastloc (f) - f->loc + 1;
  if (f->writeonly)
    sim_error ("intext: the file is writeonly");
  if (n > t.length)
    n = t.length;
  if (n > 0)
    {
      writable (&t, "intext");
      n = pread (f->fd, chars (t), n, f->loc - 1);
      if (n < 0)
	sim_error ("intext: %s", strerror (errno));
      f->loc += n;
    }
  return sim_t_sub (t, 1, n > 0 ? n : 0);
}

void
sim_file_outbytes (sim_int h, sim_text t)
{
  sim_file *f = file_of (h, "outtext");
  if (t.length == 0)
    return;
  check_write (f, t.length, "outtext");
  if (pwrite (f->fd, chars (t), t.length, f->loc - 1) != (ssize_t) t.length)
    sim_error ("outtext: %s", strerror (errno));
  f->loc += t.length;
}

/* Locks are the open file description's, so that two file objects on one
   file keep each other out as two programs do.  Where there are none,
   those of the process stand in: then the objects of one program do not,
   and closing any of them releases the program's locks on the file.  */
#ifndef F_OFD_SETLK
#define F_OFD_SETLK F_SETLK
#endif

static double
seconds (void)
{
  struct timespec t;
  clock_gettime (CLOCK_MONOTONIC, &t);
  return t.tv_sec + t.tv_nsec / 1e9;
}

/* 0 when locked, -1 when the time limit runs out, -2 for locations out of
   range, -3 when the system cannot lock the file.  A readonly file is
   locked for reading, which keeps out those that lock to write.  */
sim_int
sim_file_lock (sim_int h, sim_real t, sim_int i, sim_int j)
{
  sim_int lo = i < j ? i : j, hi = i < j ? j : i;
  struct flock fl;
  sim_file *f;
  double end;
  if (t <= 0)
    return -1;
  f = file_of (h, "lock");
  if (f->locked)
    sim_file_unlock (h);
  memset (&fl, 0, sizeof fl);
  fl.l_type = f->readonly ? F_RDLCK : F_WRLCK;
  fl.l_whence = SEEK_SET;
  if (lo != 0 || hi != 0)
    {
      if (lo < 1 || hi > f->maxloc)
	return -2;
      fl.l_start = image_offset (f, lo);
      fl.l_len = (off_t) (hi - lo + 1) * f->reclen;
    }
  end = seconds () + t;
  for (;;)
    {
      double left;
      if (fcntl (f->fd, F_OFD_SETLK, &fl) == 0)
	{
	  f->locked = true;
	  return 0;
	}
      if (errno != EAGAIN && errno != EACCES && errno != EINTR)
	return -3;
      left = end - seconds ();
      if (left <= 0)
	return -1;
      nanosleep (&(struct timespec) {0, (long) ((left < 0.01 ? left : 0.01) * 1e9)}, NULL);
    }
}

bool
sim_file_unlock (sim_int h)
{
  bool ok = sim_file_checkpoint (h);
  sim_file *f = h ? file_of (h, "unlock") : NULL;
  if (f && f->locked)
    {
      struct flock fl;
      memset (&fl, 0, sizeof fl);
      fl.l_type = F_UNLCK;
      fl.l_whence = SEEK_SET;
      fcntl (f->fd, F_OFD_SETLK, &fl);
      f->locked = false;
    }
  return ok;
}

/* Paging: eject (n) goes to line n of the page, of the next page if the
   current one is past it.  */

static void
eject (sim_file *f, sim_int n)
{
  if (n > f->lines)
    n = 1;
  if (n <= f->line)
    {
      fputc ('\f', f->fp);
      f->page++;
      f->line = 1;
    }
  for (; f->line < n; f->line++)
    fputc ('\n', f->fp);
}

void
sim_file_eject (sim_int h, sim_int n)
{
  sim_file *f = file_of (h, "eject");
  if (n <= 0)
    sim_error ("eject: parameter %lld out of range", (long long) n);
  eject (f, n);
}

void
sim_file_paging (sim_int h, sim_int lines, sim_int spacing)
{
  sim_file *f = file_of (h, "paging");
  f->lines = lines;
  f->spacing = spacing;
}

sim_int sim_file_line (sim_int h) { return file_of (h, "line")->line; }
sim_int sim_file_page (sim_int h) { return file_of (h, "page")->page; }

/* Writes n characters as a line.  On a printfile the line is the next,
   after a new page if that is past the last, and is followed by as many
   line ends as the spacing, up to the end of the page; spacing 0
   overprints.  */
static void
put_line (sim_file *f, const sim_char *c, uint32_t n)
{
  if (f->kind == SIM_PRINTFILE && f->line > f->lines)
    eject (f, 1);
  fwrite (c, 1, n, f->fp);
  if (f->kind != SIM_PRINTFILE)
    fputc ('\n', f->fp);
  else if (f->spacing == 0)
    fputc ('\r', f->fp);
  else
    {
      for (sim_int i = 0; i < f->spacing && f->line + i <= f->lines; i++)
	fputc ('\n', f->fp);
      f->line += f->spacing;
    }
}

/* Output: outimage writes the image up to its last non-blank character and
   blanks it, outrecord the image up to the position, leaving it as it
   is.  */

void
sim_file_outimage (sim_text *img, sim_int h)
{
  sim_file *f = file_of (h, "outimage");
  uint32_t n = img->length;
  sim_char *c = chars (*img);
  if (f->kind == SIM_DIRECTFILE)
    {
      direct_outimage (f, img);
      return;
    }
  while (n > 0 && c[n - 1] == ' ')
    n--;
  put_line (f, c, n);
  memset (c, ' ', img->length);
  img->off = 0;
}

void
sim_file_outrecord (sim_text *img, sim_int h)
{
  put_line (file_of (h, "outrecord"), chars (*img), img->off);
  img->off = 0;
}

/* The image up to the position, without ending the line.  */
void
sim_file_breakoutimage (sim_text *img, sim_int h)
{
  sim_file *f = file_of (h, "breakoutimage");
  sim_char *c = chars (*img);
  fwrite (c, 1, img->off, f->fp);
  fflush (f->fp);
  memset (c, ' ', img->length);
  img->off = 0;
}

void
sim_file_outchar (sim_text *img, sim_int h, sim_char c)
{
  if (img->off >= img->length)
    sim_file_outimage (img, h);
  chars (*img)[img->off++] = c;
}

void
sim_file_outtext (sim_text *img, sim_int h, sim_text t)
{
  if (img->off > 0 && t.length > img->length - img->off)
    sim_file_outimage (img, h);
  for (uint32_t i = 0; i < t.length; i++)
    sim_file_outchar (img, h, chars (t)[i]);
}

/* Places s in a field of width w: right-justified for w > 0, left for
   w < 0, exactly as long as s for w = 0.  A NULL s is too long for any.  */
static void
out_field (sim_text *img, sim_int h, const char *s, sim_int w, const char *who)
{
  sim_int l = s ? (sim_int) strlen (s) : INT64_MAX;
  sim_int width = w == 0 ? l : w < 0 ? -w : w;
  sim_char *f;
  if (width > img->length)
    sim_error ("%s: field width %lld is wider than the image", who, (long long) width);
  if (img->off + width > img->length)
    sim_file_outimage (img, h);
  f = chars (*img) + img->off;
  if (l > width)
    {
      sim_warning ("%s: text object too short", who);
      memset (f, '*', width);
    }
  else if (w >= 0)
    {
      memset (f, ' ', width - l);
      memcpy (f + width - l, s, l);
    }
  else
    {
      memcpy (f, s, l);
      memset (f + l, ' ', width - l);
    }
  img->off += width;
}

void
sim_file_outint (sim_text *img, sim_int h, sim_int i, sim_int w)
{
  char buf[NUMBUF];
  fmt_int (buf, i);
  out_field (img, h, buf, w, "outint");
}

void
sim_file_outfix (sim_text *img, sim_int h, sim_real r, sim_int n, sim_int w)
{
  char buf[NUMBUF];
  fmt_fix (buf, r, n, "outfix");
  out_field (img, h, buf, w, "outfix");
}

void
sim_file_outreal (sim_text *img, sim_int h, sim_real r, sim_int n, sim_int w)
{
  char buf[NUMBUF];
  fmt_real (buf, r, n, "outreal");
  out_field (img, h, buf, w, "outreal");
}

void
sim_file_outfrac (sim_text *img, sim_int h, sim_int i, sim_int n, sim_int w)
{
  char *buf = malloc ((size_t) img->length + 2);
  if (!buf)
    sim_error ("out of memory");
  out_field (img, h, fmt_frac (buf, (size_t) img->length + 2, i, n) ? buf : NULL, w, "outfrac");
  free (buf);
}

/* Input: inimage reads the next line into the image, blank-padded; at the
   end of the file it sets endfile and puts !25! first.  */

void
sim_file_inimage (sim_text *img, sim_int h)
{
  sim_file *f = file_of (h, "inimage");
  sim_char *c = chars (*img);
  uint32_t n = 0;
  int ch;
  if (f->kind == SIM_DIRECTFILE)
    {
      direct_inimage (f, img);
      return;
    }
  if (f->endfile)
    sim_error ("inimage: end of file");
  memset (c, ' ', img->length);
  img->off = 0;
  ch = getc (f->fp);
  if (ch == EOF)
    {
      f->endfile = true;
      if (img->length)
	c[0] = 25;
      return;
    }
  while (ch != EOF && ch != '\n')
    {
      if (n >= img->length)
	sim_error ("inimage: line longer than the image");
      c[n++] = ch;
      ch = getc (f->fp);
    }
}

bool
sim_file_endfile (sim_int h)
{
  return h ? file_of (h, "endfile")->endfile : true;
}

sim_char
sim_file_inchar (sim_text *img, sim_int h)
{
  if (img->off >= img->length)
    sim_file_inimage (img, h);
  /* A directfile's images not written are skipped.  */
  while (img->off >= img->length && img->length > 0 && file_of (h, "inchar")->kind == SIM_DIRECTFILE)
    sim_file_inimage (img, h);
  return chars (*img)[img->off++];
}

bool
sim_file_lastitem (sim_text *img, sim_int h)
{
  sim_file *f = file_of (h, "lastitem");
  for (;;)
    {
      if (f->endfile)
	return true;
      if (img->off >= img->length)
	sim_file_inimage (img, h);
      else if (chars (*img)[img->off] == ' ' || chars (*img)[img->off] == '\t')
	img->off++;
      else
	return f->endfile;
    }
}

static void
in_number (sim_text *img, sim_int h, bool real, sim_int *iv, sim_real *rv, const char *who)
{
  uint32_t i;
  if (sim_file_lastitem (img, h))
    sim_error ("%s: end of file", who);
  i = img->off;
  if (!scan_number (chars (*img), img->length, &i, real, iv, rv))
    sim_error ("%s: no number item found", who);
  img->off = i;
}

sim_int
sim_file_inint (sim_text *img, sim_int h)
{
  sim_int v = 0;
  in_number (img, h, false, &v, NULL, "inint");
  return v;
}

sim_real
sim_file_inreal (sim_text *img, sim_int h)
{
  sim_real v = 0;
  in_number (img, h, true, NULL, &v, "inreal");
  return v;
}

sim_int
sim_file_infrac (sim_text *img, sim_int h)
{
  uint32_t i;
  sim_int v = 0;
  if (sim_file_lastitem (img, h))
    sim_error ("infrac: end of file");
  i = img->off;
  if (!scan_frac (chars (*img), img->length, &i, &v, "infrac"))
    sim_error ("infrac: no grouped item found");
  img->off = i;
  return v;
}

/* inrecord reads as much of the line as the image holds, leaving the rest
   of the image as it is, and gives true if more of the line is left.  At
   the end of the file it sets endfile and puts !25! first.  */
bool
sim_file_inrecord (sim_text *img, sim_int h)
{
  sim_file *f = file_of (h, "inrecord");
  sim_char *c = chars (*img);
  uint32_t n = 0;
  int ch;
  if (f->endfile)
    sim_error ("inrecord: end of file");
  ch = getc (f->fp);
  if (ch == EOF)
    {
      f->endfile = true;
      img->off = 0;
      if (img->length)
	c[img->off++] = 25;
      return false;
    }
  while (ch != EOF && ch != '\n')
    {
      if (n == img->length)
	{
	  ungetc (ch, f->fp);
	  img->off = n;
	  return true;
	}
      c[n++] = ch;
      ch = getc (f->fp);
    }
  img->off = n;
  return false;
}

sim_text
sim_file_intext (sim_text *img, sim_int h, sim_int n)
{
  sim_text t = sim_blanks (n);
  for (sim_int i = 0; i < n; i++)
    chars (t)[i] = sim_file_inchar (img, h);
  return t;
}

/* The system files, and what is to happen at the end of the program.  */
void
sim_set_sysfiles (void *in, void *out)
{
  sim_rt->sysin_obj = in;
  sim_rt->sysout_obj = out;
}

void *sim_sysin (void) { return sim_rt->sysin_obj; }
void *sim_sysout (void) { return sim_rt->sysout_obj; }

/* ---- Arithmetic ------------------------------------------------------ */

sim_int sim_entier (sim_real r) { return (sim_int) floor (r); }
sim_int sim_round (sim_real r) { return (sim_int) floor (r + 0.5); }
sim_int sim_absi (sim_int a) { return a < 0 ? -a : a; }
sim_int sim_signi (sim_int a) { return (a > 0) - (a < 0); }
sim_int sim_signr (sim_real a) { return (a > 0) - (a < 0); }
sim_int sim_maxi (sim_int a, sim_int b) { return a > b ? a : b; }
sim_int sim_mini (sim_int a, sim_int b) { return a < b ? a : b; }
sim_char sim_tochar (sim_int i) { return (sim_char) i; }
sim_int sim_rank (sim_char c) { return c; }
bool sim_letter (sim_char c) { return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z'); }
bool sim_digit (sim_char c) { return c >= '0' && c <= '9'; }

sim_int
sim_idiv (sim_int a, sim_int b)
{
  if (b == 0)
    sim_error ("integer division by zero");
  return a / b;
}

sim_int
sim_rem (sim_int a, sim_int b)
{
  if (b == 0)
    sim_error ("rem: division by zero");
  return a % b;
}

sim_int
sim_mod (sim_int a, sim_int b)
{
  sim_int r;
  if (b == 0)
    sim_error ("mod: division by zero");
  r = a % b;
  if (r != 0 && ((r < 0) != (b < 0)))
    r += b;
  return r;
}

sim_int
sim_powii (sim_int a, sim_int b)
{
  sim_int r = 1;
  if (b < 0)
    sim_error ("integer raised to a negative power");
  if (a == 0 && b == 0)
    sim_error ("0 ** 0 is undefined");
  while (b > 0)
    {
      if (b & 1)
	r *= a;
      a *= a;
      b >>= 1;
    }
  return r;
}

sim_real
sim_powri (sim_real a, sim_int b)
{
  sim_real r = 1.0;
  bool neg = b < 0;
  if (a == 0.0 && b <= 0)
    sim_error ("0.0 raised to a non-positive power");
  if (neg)
    b = -b;
  while (b > 0)
    {
      if (b & 1)
	r *= a;
      a *= a;
      b >>= 1;
    }
  return neg ? 1.0 / r : r;
}

sim_real
sim_powrr (sim_real a, sim_real b)
{
  if (a < 0.0 || (a == 0.0 && b <= 0.0))
    sim_error ("illegal arguments to **");
  return pow (a, b);
}

sim_real
sim_sqrt (sim_real r)
{
  if (r < 0.0)
    sim_error ("sqrt of a negative number");
  return sqrt (r);
}

sim_real
sim_ln (sim_real r)
{
  if (r <= 0.0)
    sim_error ("ln of a non-positive number");
  return log (r);
}

sim_real
sim_log10 (sim_real r)
{
  if (r <= 0.0)
    sim_error ("log10 of a non-positive number");
  return log10 (r);
}

sim_real sim_addepsilon (sim_real r) { return nextafter (r, INFINITY); }
sim_real sim_subepsilon (sim_real r) { return nextafter (r, -INFINITY); }

sim_real
sim_cotan (sim_real r)
{
  sim_real t = tan (r);
  if (t == 0.0)
    sim_error ("cotan of zero");
  return 1.0 / t;
}

sim_real
sim_arcsin (sim_real r)
{
  if (r < -1.0 || r > 1.0)
    sim_error ("arcsin of a number outside [-1, 1]");
  return asin (r);
}

sim_real
sim_arccos (sim_real r)
{
  if (r < -1.0 || r > 1.0)
    sim_error ("arccos of a number outside [-1, 1]");
  return acos (r);
}

/* In (-pi, pi], with y = 0 giving 0 for a positive x and pi for a negative
   one (9.4).  */
sim_real
sim_arctan2 (sim_real y, sim_real x)
{
  if (y == 0.0)
    {
      if (x == 0.0)
	sim_error ("arctan2 of (0, 0)");
      return x > 0.0 ? 0.0 : acos (-1.0);
    }
  return atan2 (y, x);
}

bool
sim_fortest_i (sim_int v, sim_int until, sim_int step)
{
  return (v - until) * sim_signi (step) <= 0;
}

bool
sim_fortest_r (sim_real v, sim_real until, sim_real step)
{
  return (v - until) * sim_signr (step) <= 0;
}

/* ---- Labels and non-local jumps ------------------------------------- */

static _Noreturn void goto_other_context (sim_label l);

void
sim_unwind_push (sim_unwind *u, void *frame, int level)
{
  u->prev = sim_rt->unwind_top;
  u->frame = frame;
  u->level = level;
  sim_rt->unwind_top = u;
}

void
sim_unwind_pop (sim_unwind *u)
{
  sim_rt->unwind_top = u->prev;
}

void
sim_goto (sim_label l)
{
  sim_unwind *u;
  int level = l.index >> 16;
  if (!l.frame)
    sim_error ("goto an undefined label");
  for (u = sim_rt->unwind_top; u; u = u->prev)
    if (u->frame == l.frame && u->level == level)
      {
	sim_rt->unwind_top = u;
	sim_rt->goto_index = l.index & 0xffff;
	longjmp (u->jb, 1);
      }
  if (level)
    for (u = sim_rt->unwind_top; u; u = u->prev)
      if (u->frame == l.frame)
	{
	  if (u->level < level)
	    {
	      sim_rt->entry = l;
	      sim_rt->unwind_top = u;
	      sim_rt->goto_index = 0;
	      longjmp (u->jb, 1);
	    }
	  break;
	}
  goto_other_context (l);
}

int
sim_label_index (void)
{
  return sim_rt->goto_index;
}

int
sim_enter (void *obj, int level)
{
  int target;
  if (sim_rt->entry.frame != obj)
    return 0;
  target = sim_rt->entry.index >> 16;
  if (target > level)
    return 1;
  if (target == level)
    {
      int index = sim_rt->entry.index & 0xffff;
      sim_rt->entry.frame = NULL;
      return index + 1;
    }
  sim_rt->entry.frame = NULL;
  return 0;
}

sim_int
sim_switch_index (sim_int i, sim_int n)
{
  if (i < 1 || i > n)
    sim_error ("switch index %" PRId64 " outside 1:%" PRId64, i, n);
  return i - 1;
}

/* ---- Random drawing --------------------------------------------------- */

/* A basic drawing advances the stream by the multiplicative method the
   standard gives as an example, U := U * 5**27 on 64 bits, kept odd; the
   drawing is the upper 63 bits.  cim's generator is the same, so a stream
   gives the same numbers under both.  */
#define STREAM_MULTIPLIER UINT64_C (7450580596923828125)	/* 5**27 */
#define STREAM_RANGE 9223372036854775808.0	/* 2**63 */

static uint64_t
advance (sim_int *u)
{
  uint64_t v = ((uint64_t) *u * STREAM_MULTIPLIER) | 1;
  *u = (sim_int) v;
  return v >> 1;
}

/* A basic drawing as a real in (0, 1).  */
static sim_real
basic (sim_int *u)
{
  return ((sim_real) advance (u) + 0.5) / STREAM_RANGE;
}

bool
sim_draw (sim_real a, sim_int *u)
{
  return basic (u) < a;
}

sim_int
sim_randint (sim_int a, sim_int b, sim_int *u)
{
  sim_real r;
  if (b < a)
    sim_error ("randint: the second parameter is less than the first");
  r = (sim_real) advance (u) * ((sim_real) b - (sim_real) a + 1.0) / STREAM_RANGE + (sim_real) a;
  return (sim_int) floor (r);
}

sim_real
sim_uniform (sim_real a, sim_real b, sim_int *u)
{
  if (b < a)
    sim_error ("uniform: the second parameter is less than the first");
  return basic (u) * (b - a) + a;
}

/* By the rational approximation of the inverse of the normal distribution
   of Odeh and Evans (Applied Statistics 23, 1974).  */
sim_real
sim_normal (sim_real a, sim_real b, sim_int *u)
{
  static const sim_real p[] = {
    -0.322232431088, -1.0, -0.342242088547, -0.0204231210245, -0.0000453642210148
  };
  static const sim_real q[] = {
    0.099348462606, 0.588581570495, 0.531103462366, 0.10353775285, 0.0038560700634
  };
  sim_real v = basic (u);
  sim_real tail = v > 0.5 ? 1.0 - v : v;
  sim_real y = sqrt (-log (tail * tail));
  sim_real x = y + ((((y * p[4] + p[3]) * y + p[2]) * y + p[1]) * y + p[0])
    / ((((y * q[4] + q[3]) * y + q[2]) * y + q[1]) * y + q[0]);
  return b * (v < 0.5 ? -x : x) + a;
}

sim_real
sim_negexp (sim_real a, sim_int *u)
{
  if (a <= 0.0)
    sim_error ("negexp: the parameter is not positive");
  return -log (basic (u)) / a;
}

/* The number of drawings after the first before their product falls below
   e**-a.  */
sim_int
sim_poisson (sim_real a, sim_int *u)
{
  sim_real limit = exp (-a);
  sim_real product = basic (u);
  sim_int n = 0;
  while (product >= limit)
    {
      product *= basic (u);
      n++;
    }
  return n;
}

/* With c the whole part of b, short of b if b is whole, the sum of the
   logarithms of c drawings and b - c times that of one more.  */
sim_real
sim_erlang (sim_real a, sim_real b, sim_int *u)
{
  sim_real sum = 0.0, whole;
  if (a <= 0.0 || b <= 0.0)
    sim_error ("erlang: a parameter is not positive");
  whole = floor (b);
  if (whole == b)
    whole -= 1.0;
  for (sim_real i = 0.0; i < whole; i += 1.0)
    sum += log (basic (u));
  return -(sum + (b - whole) * log (basic (u))) / (a * b);
}

/* The elements of the one-dimensional real array a.  */
static const sim_real *
real_vector (const sim_array *a, const char *who)
{
  if (!a)
    sim_error ("%s: array is none", who);
  if (a->dims != 1)
    sim_error ("%s: the array has more than one dimension", who);
  return (const sim_real *) a->data;
}

/* The first index i with a(i) above a drawing, or one past the last.  */
sim_int
sim_discrete (const sim_array *a, sim_int *u)
{
  const sim_real *e = real_vector (a, "discrete");
  sim_real v = basic (u);
  sim_int j = 0;
  while (j < a->count && e[j] <= v)
    j++;
  return a->bounds[0] + j;
}

/* Interpolates b at a drawing between the points of a, which rise from 0
   to 1.  */
sim_real
sim_linear (const sim_array *a, const sim_array *b, sim_int *u)
{
  const sim_real *x = real_vector (a, "linear");
  const sim_real *y = real_vector (b, "linear");
  sim_real v, d;
  sim_int j = 0;
  if (a->count != b->count)
    sim_error ("linear: the arrays differ in length");
  if (x[0] != 0.0 || x[a->count - 1] != 1.0)
    sim_error ("linear: the first array does not go from 0 to 1");
  v = basic (u);
  while (x[j] < v)
    j++;
  d = x[j] - x[j - 1];
  if (d == 0.0)
    return y[j - 1];
  return y[j - 1] + (y[j] - y[j - 1]) * (v - x[j - 1]) / d;
}

/* The index at which the running sum of a reaches a drawing of the sum,
   at most the last.  */
sim_int
sim_histd (const sim_array *a, sim_int *u)
{
  const sim_real *e = real_vector (a, "histd");
  sim_real total = 0.0, weight, sum = 0.0;
  sim_int j;
  for (j = 0; j < a->count; j++)
    total += e[j];
  weight = basic (u) * total;
  for (j = 0; j < a->count - 1; j++)
    {
      sum += e[j];
      if (sum >= weight)
	break;
    }
  return a->bounds[0] + j;
}

/* Adds d to the element of a for the first bound in b at or above c, or to
   the last element of a if c is above them all.  */
void
sim_histo (sim_array *a, const sim_array *b, sim_real c, sim_real d)
{
  sim_real *e = (sim_real *) real_vector (a, "histo");
  const sim_real *bounds = real_vector (b, "histo");
  sim_int j = 0;
  if (a->count != b->count + 1)
    sim_error ("histo: the first array is not one longer than the second");
  while (j < b->count && c > bounds[j])
    j++;
  e[j] += d;
}

/* ---- Coroutines -------------------------------------------------------- */

void sim_ctx_switch (void **save, void *to);
void *sim_ctx_init (void *top, void (*entry) (void *), void *arg);


static size_t
stack_size (void)
{
  static size_t size;
  const char *s;
  if (!size)
    {
      s = getenv ("SIMULA_STACK_KB");
      size = (s && atol (s) > 0 ? (size_t) atol (s) : 256) * 1024;
    }
  return size;
}

void
sim_release_stack (sim_ctx *c)
{
  if (!c->stack)
    return;
  if (sim_rt->stack_cache_n < STACK_CACHE)
    sim_rt->stack_cache[sim_rt->stack_cache_n++] = c->stack;
  else
    munmap (c->stack, c->size);
  c->stack = NULL;
}

static void
after_switch (void)
{
  while (sim_rt->to_free)
    {
      sim_ctx *c = sim_rt->to_free;
      sim_rt->to_free = c->next_free;
      sim_release_stack (c);
    }
  if (sim_rt->goto_pending)
    {
      sim_rt->goto_pending = false;
      sim_goto (sim_goto_target);
    }
}

/* Suspends the running context and continues `to`.  */
static void
transfer (sim_ctx *to)
{
  sim_ctx *from = sim_cur;
  from->unwind = sim_rt->unwind_top;
  from->pos = sim_pos;
  sim_cur = to;
  sim_rt->unwind_top = to->unwind;
  sim_pos = to->pos;
  sim_ctx_switch (&from->sp, to->sp);
  after_switch ();
}

/* Where the operating chain of x continues once x detaches or ends: the
   main component of its system if x is resumed, else its caller.  */
static sim_ctx *
return_point (const sim_object *x)
{
  return x->state == SIM_RESUMED ? x->comp->sys->main_rp : x->comp->ret;
}

/* Ends the object whose body has run to completion, or that a jump has
   left, and continues `to`.  */
static void
terminate (sim_object *x)
{
  if (x->state == SIM_RESUMED)
    x->comp->sys->operating = NULL;
  x->state = SIM_TERMINATED;
  x->comp->ctx.next_free = sim_rt->to_free;
  sim_rt->to_free = &x->comp->ctx;
}

static void
component_entry (void *arg)
{
  sim_object *x = arg;
  sim_ctx *to;
  after_switch ();
  x->cls->bodies[0] (x);
  to = return_point (x);
  terminate (x);
  transfer (to);
  abort ();
}

static void
component_start (sim_object *x, struct sim_system *sys)
{
  struct sim_component *c = sim_gc_alloc (sizeof *c, SIM_GC_COMPONENT, NULL);
  size_t page = (size_t) sysconf (_SC_PAGESIZE);
  int flags = MAP_PRIVATE | MAP_ANONYMOUS;
#ifdef MAP_NORESERVE
  flags |= MAP_NORESERVE;
#endif
  c->ctx.size = stack_size () + page;
  if (sim_rt->stack_cache_n)
    c->ctx.stack = sim_rt->stack_cache[--sim_rt->stack_cache_n];
  else
    {
      c->ctx.stack = mmap (NULL, c->ctx.size, PROT_READ | PROT_WRITE, flags, -1, 0);
      if (c->ctx.stack == MAP_FAILED)
	sim_error ("out of memory for the stack of an object of class %s", x->cls->name);
      mprotect (c->ctx.stack, page, PROT_NONE);
    }
  c->ctx.sp = sim_ctx_init ((char *) c->ctx.stack + c->ctx.size, component_entry, x);
  c->ctx.pos = sim_pos;
  c->ctx.owner = x;
  c->sys = sys;
  x->comp = c;
  x->state = SIM_ATTACHED;
  c->ret = sim_cur;
  transfer (&c->ctx);
}

static const char *
state_name (const sim_object *o)
{
  switch (o->state)
    {
    case SIM_ATTACHED:
      return "attached";
    case SIM_DETACHED:
      return "detached";
    case SIM_RESUMED:
      return "resumed";
    default:
      return "terminated";
    }
}

void
sim_detach (void *x)
{
  sim_object *o = sim_chk (x);
  if (o->cls->block)
    return;
  if (!o->cls->may_detach)
    sim_error ("detach: an object of class %s cannot detach", o->cls->name);
  switch (o->state)
    {
    case SIM_ATTACHED:
      o->state = SIM_DETACHED;
      o->comp->rp = sim_cur;
      transfer (o->comp->ret);
      break;
    case SIM_RESUMED:
      o->state = SIM_DETACHED;
      o->comp->rp = sim_cur;
      o->comp->sys->operating = NULL;
      transfer (o->comp->sys->main_rp);
      break;
    default:
      sim_error ("detach: the object of class %s is %s", o->cls->name, state_name (o));
    }
}

void
sim_resume (void *x)
{
  sim_object *o = sim_chk (x);
  if (o->state == SIM_RESUMED)
    return;
  if (o->state != SIM_DETACHED)
    sim_error ("resume: the object of class %s is %s", o->cls->name, state_name (o));
  if (!o->comp->sys)
    sim_error ("resume: the object of class %s is not local to a system head", o->cls->name);
  struct sim_system *sys = o->comp->sys;
  if (sys->operating)
    {
      sys->operating->state = SIM_DETACHED;
      sys->operating->comp->rp = sim_cur;
    }
  else
    sys->main_rp = sim_cur;
  sys->operating = o;
  o->state = SIM_RESUMED;
  transfer (o->comp->rp);
}

void
sim_call (void *x)
{
  sim_object *o = sim_chk (x);
  if (o->state != SIM_DETACHED)
    sim_error ("call: the object of class %s is %s", o->cls->name, state_name (o));
  o->state = SIM_ATTACHED;
  o->comp->ret = sim_cur;
  transfer (o->comp->rp);
}

static const uint32_t system_refs[] = {
  offsetof (struct sim_system, operating),
  offsetof (struct sim_system, main_rp),
  SIM_REFS_END
};

static struct sim_system *
system_new (void)
{
  return sim_gc_alloc (sizeof (struct sim_system), SIM_GC_REFS, system_refs);
}

void *
sim_system (void **slot)
{
  if (!slot)
    return &sim_program_system;
  if (!*slot)
    *slot = system_new ();
  return *slot;
}

void *
sim_block_system (void *x)
{
  sim_object *o = x;
  if (!o->cls->block)
    return NULL;
  if (!o->sys)
    o->sys = system_new ();
  return o->sys;
}

static bool
has_frame (const sim_unwind *u, const void *frame)
{
  for (; u; u = u->prev)
    if (u->frame == frame)
      return true;
  return false;
}

/* A jump to a label outside the running context: the objects whose
   sim_operating chains it leaves are terminated, back to the context holding
   the label's activation, which then makes the jump.  */
static void
goto_other_context (sim_label l)
{
  sim_ctx *c = sim_cur;
  while (c->owner)
    {
      sim_object *x = c->owner;
      sim_ctx *next = return_point (x);
      terminate (x);
      if (has_frame (next->unwind, l.frame))
	{
	  sim_rt->goto_pending = true;
	  sim_goto_target = l;
	  transfer (next);
	}
      c = next;
    }
  sim_error ("goto a label whose block is no longer active");
}

/* ---- Name parameters ------------------------------------------------- */

void
sim_name_assign_error (void)
{
  sim_error ("assignment to a name parameter whose actual parameter "
	     "is not a variable");
}

/* ---- External C procedures ------------------------------------------- */

char *
sim_text_cstr (sim_text t)
{
  char *s = malloc (t.length + 1);
  if (!s)
    sim_error ("out of memory");
  if (t.length)
    memcpy (s, chars (t), t.length);
  s[t.length] = 0;
  return s;
}

char *
sim_text_chars (sim_text t)
{
  return t.obj ? (char *) chars (t) : NULL;
}

void *
sim_array_elems (sim_array *a)
{
  return a ? a->data : NULL;
}

void *
sim_array_elems_copy (sim_array *a)
{
  size_t n;
  void *p;
  if (!a)
    return NULL;
  n = (size_t) a->count * a->elem_size;
  p = malloc (n ? n : 1);
  if (!p)
    sim_error ("out of memory");
  memcpy (p, a->data, n);
  return p;
}

sim_text
sim_cstr_text (const char *s)
{
  size_t n;
  sim_text t;
  if (!s)
    return SIM_NOTEXT;
  n = strlen (s);
  t = new_text ((sim_int) n);
  if (n)
    memcpy (chars (t), s, n);
  return t;
}

/* ---- Procedure parameters -------------------------------------------- */

static const uint32_t closure_refs[] = { offsetof (sim_closure, env), SIM_REFS_END };

void *
sim_closure_box (sim_closure c)
{
  sim_closure *b = sim_alloc (sizeof *b, closure_refs);
  *b = c;
  return b;
}

sim_closure
sim_closure_unbox (void *box)
{
  return *(sim_closure *) box;
}

/* ---- Procedures specified without parameters ------------------------- */

enum arg_kind
{
  ARG_NONE,
  ARG_NAME,
  ARG_ARRAY,
  ARG_PROC,
  ARG_VALUE
};

/* A value of any type, as a thunk or a closure gives it.  */
typedef union
{
  sim_int i;
  sim_real r;
  bool b;
  sim_char c;
  sim_text t;
  void *p;
} anyval;

typedef struct
{
  sim_int kind;			/* enum arg_kind */
  sim_int type;			/* enum sim_type */
  const sim_class *q;
  union
  {
    sim_name name;
    sim_array *array;
    sim_closure proc;
    anyval value;
  };
} arg;

typedef struct
{
  sim_int n;
  arg a[];
} args;

#define NAME_FN(T, n) ((T (*) (void *, sim_int, T, void *)) (n).fn)
#define PROC_FN(T, c) ((T (*) (void *, void *)) (c).fn)

void *
sim_args_new (sim_int n)
{
  args *x = sim_gc_alloc (sizeof (args) + n * sizeof (arg), SIM_GC_WORDS, NULL);
  x->n = n;
  return x;
}

static arg *
arg_at (void *x, sim_int k)
{
  return &((args *) x)->a[k];
}

void
sim_args_name (void *x, sim_int k, sim_int type, const sim_class *q, sim_name n)
{
  *arg_at (x, k) = (arg) { .kind = ARG_NAME, .type = type, .q = q, .name = n };
}

void
sim_args_array (void *x, sim_int k, sim_int type, const sim_class *q, sim_array *a)
{
  *arg_at (x, k) = (arg) { .kind = ARG_ARRAY, .type = type, .q = q, .array = a };
}

void
sim_args_proc (void *x, sim_int k, sim_int type, const sim_class *q, sim_closure c)
{
  *arg_at (x, k) = (arg) { .kind = ARG_PROC, .type = type, .q = q, .proc = c };
}

#define PUT(T, suffix, code, field)					\
  void									\
  sim_args_put_##suffix (void *x, sim_int k, T v)			\
  {									\
    *arg_at (x, k) = (arg) { .kind = ARG_VALUE, .type = code, .value.field = v }; \
  }
PUT (sim_int, int, SIM_T_INT, i)
PUT (sim_real, real, SIM_T_REAL, r)
PUT (bool, bool, SIM_T_BOOL, b)
PUT (sim_char, char, SIM_T_CHAR, c)
PUT (sim_text, text, SIM_T_TEXT, t)
#undef PUT

void
sim_args_put_ref (void *x, sim_int k, const sim_class *q, void *v)
{
  *arg_at (x, k) = (arg) { .kind = ARG_VALUE, .type = SIM_T_REF, .q = q, .value.p = v };
}

void
sim_args_count (void *x, sim_int n)
{
  sim_int given = ((args *) x)->n;
  if (given != n)
    sim_error ("a procedure taking %" PRId64 " parameter(s) is called "
	       "with %" PRId64, n, given);
}

static const char *
type_name (sim_int type, const sim_class *q)
{
  switch (type)
    {
    case SIM_T_INT:
      return "integer";
    case SIM_T_REAL:
      return "real";
    case SIM_T_BOOL:
      return "Boolean";
    case SIM_T_CHAR:
      return "character";
    case SIM_T_TEXT:
      return "text";
    case SIM_T_REF:
      return q ? q->name : "ref";
    default:
      return "no type";
    }
}

static const char *
kind_name (sim_int kind)
{
  switch (kind)
    {
    case ARG_ARRAY:
      return "an array";
    case ARG_PROC:
      return "a procedure";
    default:
      return "a value";
    }
}

static _Noreturn void
mismatch (sim_int k, const char *given, const char *want)
{
  sim_error ("parameter %" PRId64 " of a formal procedure is %s, where "
	     "%s is specified", k + 1, given, want);
}

static _Noreturn void
wrong_kind (sim_int k, const arg *a, const char *want)
{
  mismatch (k, kind_name (a->kind), want);
}

static _Noreturn void
wrong_type (sim_int k, const arg *a, sim_int type, const sim_class *q)
{
  char given[200], want[200];
  snprintf (given, sizeof given, "of type %s", type_name (a->type, a->q));
  snprintf (want, sizeof want, "type %s", type_name (type, q));
  mismatch (k, given, want);
}

/* Whether class a is b or has it in its prefix chain; NULL, none's
   type, is in every class.  */
static bool
class_in (const sim_class *a, const sim_class *b)
{
  return !a || (b && a->depth >= b->depth && a->chain[b->depth - 1] == b);
}

/* The value a procedure gives when called without parameters.  */
static anyval
call_proc (sim_closure c, sim_int type)
{
  anyval v = { 0 };
  void *none = sim_args_new (0);
  switch (type)
    {
    case SIM_T_INT:
      v.i = PROC_FN (sim_int, c) (c.env, none);
      break;
    case SIM_T_REAL:
      v.r = PROC_FN (sim_real, c) (c.env, none);
      break;
    case SIM_T_BOOL:
      v.b = PROC_FN (bool, c) (c.env, none);
      break;
    case SIM_T_CHAR:
      v.c = PROC_FN (sim_char, c) (c.env, none);
      break;
    case SIM_T_TEXT:
      v.t = PROC_FN (sim_text, c) (c.env, none);
      break;
    case SIM_T_REF:
      v.p = PROC_FN (void *, c) (c.env, none);
      break;
    default:
      PROC_FN (void, c) (c.env, none);
    }
  return v;
}

/* The value of a name parameter of type `type`: operation 0 of its thunk.  */
static anyval
get_name (sim_name n, sim_int type)
{
  anyval v = { 0 };
  switch (type)
    {
    case SIM_T_INT:
      v.i = NAME_FN (sim_int, n) (n.env, 0, 0, NULL);
      break;
    case SIM_T_REAL:
      v.r = NAME_FN (sim_real, n) (n.env, 0, 0, NULL);
      break;
    case SIM_T_BOOL:
      v.b = NAME_FN (bool, n) (n.env, 0, false, NULL);
      break;
    case SIM_T_CHAR:
      v.c = NAME_FN (sim_char, n) (n.env, 0, 0, NULL);
      break;
    case SIM_T_TEXT:
      v.t = NAME_FN (sim_text, n) (n.env, 0, SIM_NOTEXT, NULL);
      break;
    case SIM_T_REF:
      v.p = NAME_FN (void *, n) (n.env, 0, NULL, NULL);
      break;
    }
  return v;
}

/* The value of parameter k for a formal of the type given, converted to
   it: an integer and a real each to the other, a reference checked to be
   in the qualification.  */
static anyval
get_value (void *x, sim_int k, sim_int type, const sim_class *q)
{
  arg *a = arg_at (x, k);
  anyval v;
  switch (a->kind)
    {
    case ARG_NAME:
      v = get_name (a->name, a->type);
      break;
    case ARG_PROC:
      if (a->type == SIM_T_VOID)
	wrong_kind (k, a, "a value");
      v = call_proc (a->proc, a->type);
      break;
    case ARG_VALUE:
      v = a->value;
      break;
    default:
      wrong_kind (k, a, "a value");
    }
  if (a->type == type)
    {
      if (type == SIM_T_REF)
	sim_qua (v.p, q);
      return v;
    }
  if (a->type == SIM_T_INT && type == SIM_T_REAL)
    return (anyval) { .r = (sim_real) v.i };
  if (a->type == SIM_T_REAL && type == SIM_T_INT)
    return (anyval) { .i = sim_round (v.r) };
  wrong_type (k, a, type, q);
}

sim_int
sim_args_get_int (void *x, sim_int k)
{
  return get_value (x, k, SIM_T_INT, NULL).i;
}

sim_real
sim_args_get_real (void *x, sim_int k)
{
  return get_value (x, k, SIM_T_REAL, NULL).r;
}

bool
sim_args_get_bool (void *x, sim_int k)
{
  return get_value (x, k, SIM_T_BOOL, NULL).b;
}

sim_char
sim_args_get_char (void *x, sim_int k)
{
  return get_value (x, k, SIM_T_CHAR, NULL).c;
}

sim_text
sim_args_get_text (void *x, sim_int k)
{
  return get_value (x, k, SIM_T_TEXT, NULL).t;
}

void *
sim_args_get_ref (void *x, sim_int k, const sim_class *q)
{
  return get_value (x, k, SIM_T_REF, q).p;
}

/* Thunks the runtime makes, each with a box as environment.  */

/* A procedure called for its value; it cannot be assigned to.  */
static const uint32_t proc_box_refs[] = { offsetof (sim_closure, env), SIM_REFS_END };

#define PROC_THUNK(T, suffix, code)				\
  static T							\
  proc_thunk_##suffix (void *env, sim_int op, T v, void *loc)	\
  {								\
    (void) loc;							\
    if (op == 0)						\
      return PROC_FN (T, *(sim_closure *) env) (((sim_closure *) env)->env, sim_args_new (0)); \
    if (op != 3)						\
      sim_name_assign_error ();					\
    return v;							\
  }
PROC_THUNK (sim_int, int, SIM_T_INT)
PROC_THUNK (sim_real, real, SIM_T_REAL)
PROC_THUNK (bool, bool, SIM_T_BOOL)
PROC_THUNK (sim_char, char, SIM_T_CHAR)
PROC_THUNK (sim_text, text, SIM_T_TEXT)
PROC_THUNK (void *, ref, SIM_T_REF)
#undef PROC_THUNK

/* A value, a variable of its own.  */
static const uint32_t value_box_refs[] = { offsetof (anyval, p), SIM_REFS_END };
static const uint32_t text_box_refs[] = { offsetof (anyval, t.obj), SIM_REFS_END };

#define VALUE_THUNK(T, field)					\
  static T							\
  value_thunk_##field (void *env, sim_int op, T v, void *loc)	\
  {								\
    (void) loc;							\
    anyval *b = env;						\
    if (op == 0)						\
      return b->field;						\
    if (op == 1)						\
      b->field = v;						\
    return v;							\
  }
VALUE_THUNK (sim_int, i)
VALUE_THUNK (sim_real, r)
VALUE_THUNK (bool, b)
VALUE_THUNK (sim_char, c)
VALUE_THUNK (void *, p)
#undef VALUE_THUNK

static sim_text
value_thunk_t (void *env, sim_int op, sim_text v, void *loc)
{
  (void) loc;
  anyval *b = env;
  if (op == 0)
    return b->t;
  if (op == 1)
    b->t = v;
  else if (op == 2)
    sim_textassign (b->t, v);
  return v;
}

/* A name parameter of another type: an integer one as a real or the other
   way round, or a reference one of another qualification, whose values
   are checked to be in the qualification of the side they go to.  */
typedef struct
{
  sim_name n;
  const sim_class *from;	/* the actual parameter's */
  const sim_class *to;		/* the formal's */
} conv_box;

static const uint32_t conv_box_refs[] = { offsetof (conv_box, n.env), SIM_REFS_END };

static sim_real
conv_thunk_real (void *env, sim_int op, sim_real v, void *loc)
{
  conv_box *b = env;
  if (op == 0)
    return (sim_real) NAME_FN (sim_int, b->n) (b->n.env, 0, 0, NULL);
  NAME_FN (sim_int, b->n) (b->n.env, op, op == 3 ? 0 : sim_round (v), loc);
  return v;
}

static sim_int
conv_thunk_int (void *env, sim_int op, sim_int v, void *loc)
{
  conv_box *b = env;
  if (op == 0)
    return sim_round (NAME_FN (sim_real, b->n) (b->n.env, 0, 0, NULL));
  NAME_FN (sim_real, b->n) (b->n.env, op, (sim_real) v, loc);
  return v;
}

static void *
conv_thunk_ref (void *env, sim_int op, void *v, void *loc)
{
  conv_box *b = env;
  if (op == 0)
    {
      void *r = NAME_FN (void *, b->n) (b->n.env, 0, NULL, NULL);
      return b->to ? sim_qua (r, b->to) : r;
    }
  if (op == 1 && b->from)
    sim_qua (v, b->from);
  NAME_FN (void *, b->n) (b->n.env, op, v, loc);
  return v;
}

static sim_name
make_name (void (*fn) (void), size_t size, const uint32_t *refs, const void *box)
{
  void *b = sim_alloc (size, refs);
  memcpy (b, box, size);
  return (sim_name) { fn, b };
}

sim_name
sim_args_get_name (void *x, sim_int k, sim_int type, const sim_class *q)
{
  arg *a = arg_at (x, k);
  sim_name n;
  switch (a->kind)
    {
    case ARG_NAME:
      n = a->name;
      break;
    case ARG_PROC:
      {
	void (*fn) (void);
	switch (a->type)
	  {
	  case SIM_T_INT:
	    fn = (void (*) (void)) proc_thunk_int;
	    break;
	  case SIM_T_REAL:
	    fn = (void (*) (void)) proc_thunk_real;
	    break;
	  case SIM_T_BOOL:
	    fn = (void (*) (void)) proc_thunk_bool;
	    break;
	  case SIM_T_CHAR:
	    fn = (void (*) (void)) proc_thunk_char;
	    break;
	  case SIM_T_TEXT:
	    fn = (void (*) (void)) proc_thunk_text;
	    break;
	  case SIM_T_REF:
	    fn = (void (*) (void)) proc_thunk_ref;
	    break;
	  default:
	    wrong_kind (k, a, "a value");
	  }
	n = make_name (fn, sizeof a->proc, proc_box_refs, &a->proc);
	break;
      }
    case ARG_VALUE:
      {
	void (*fn) (void);
	const uint32_t *refs = NULL;
	switch (a->type)
	  {
	  case SIM_T_INT:
	    fn = (void (*) (void)) value_thunk_i;
	    break;
	  case SIM_T_REAL:
	    fn = (void (*) (void)) value_thunk_r;
	    break;
	  case SIM_T_BOOL:
	    fn = (void (*) (void)) value_thunk_b;
	    break;
	  case SIM_T_CHAR:
	    fn = (void (*) (void)) value_thunk_c;
	    break;
	  case SIM_T_TEXT:
	    fn = (void (*) (void)) value_thunk_t;
	    refs = text_box_refs;
	    break;
	  default:
	    fn = (void (*) (void)) value_thunk_p;
	    refs = value_box_refs;
	  }
	n = make_name (fn, sizeof a->value, refs, &a->value);
	break;
      }
    default:
      wrong_kind (k, a, "a value");
    }
  if (a->type == type)
    {
      if (type != SIM_T_REF || a->q == q)
	return n;
      conv_box b = { n, a->q, q };
      return make_name ((void (*) (void)) conv_thunk_ref, sizeof b, conv_box_refs, &b);
    }
  conv_box b = { n, NULL, NULL };
  if (a->type == SIM_T_INT && type == SIM_T_REAL)
    return make_name ((void (*) (void)) conv_thunk_real, sizeof b, conv_box_refs, &b);
  if (a->type == SIM_T_REAL && type == SIM_T_INT)
    return make_name ((void (*) (void)) conv_thunk_int, sizeof b, conv_box_refs, &b);
  wrong_type (k, a, type, q);
}

sim_array *
sim_args_get_array (void *x, sim_int k, sim_int type, const sim_class *q)
{
  arg *a = arg_at (x, k);
  if (a->kind != ARG_ARRAY)
    wrong_kind (k, a, "an array");
  if (a->type != type || a->q != q)
    {
      char given[200], want[200];
      snprintf (given, sizeof given, "%s array", type_name (a->type, a->q));
      snprintf (want, sizeof want, "%s array", type_name (type, q));
      mismatch (k, given, want);
    }
  return a->array;
}

/* An array for a formal array called by name.  */
sim_name
sim_args_get_array_name (void *x, sim_int k, sim_int type, const sim_class *q)
{
  anyval v = { .p = sim_args_get_array (x, k, type, q) };
  return make_name ((void (*) (void)) value_thunk_p, sizeof v, value_box_refs, &v);
}

/* A typed procedure standing for an untyped one: called for its effect.  */
#define DROP(T, suffix)						\
  static void							\
  drop_##suffix (void *env, void *x)				\
  {								\
    sim_closure c = sim_closure_unbox (env);			\
    PROC_FN (T, c) (c.env, x);					\
  }
DROP (sim_int, int)
DROP (sim_real, real)
DROP (bool, bool)
DROP (sim_char, char)
DROP (sim_text, text)
DROP (void *, ref)
#undef DROP

sim_closure
sim_args_get_proc (void *x, sim_int k, sim_int type, const sim_class *q)
{
  arg *a = arg_at (x, k);
  if (a->kind != ARG_PROC)
    wrong_kind (k, a, "a procedure");
  if (a->type == type && (type != SIM_T_REF || class_in (a->q, q)))
    return a->proc;
  if (type != SIM_T_VOID)
    {
      char given[200], want[200];
      snprintf (given, sizeof given, "a procedure of type %s", type_name (a->type, a->q));
      snprintf (want, sizeof want, "type %s", type_name (type, q));
      mismatch (k, given, want);
    }
  void (*fn) (void);
  switch (a->type)
    {
    case SIM_T_INT:
      fn = (void (*) (void)) drop_int;
      break;
    case SIM_T_REAL:
      fn = (void (*) (void)) drop_real;
      break;
    case SIM_T_BOOL:
      fn = (void (*) (void)) drop_bool;
      break;
    case SIM_T_CHAR:
      fn = (void (*) (void)) drop_char;
      break;
    case SIM_T_TEXT:
      fn = (void (*) (void)) drop_text;
      break;
    default:
      fn = (void (*) (void)) drop_ref;
    }
  return (sim_closure) { fn, sim_closure_box (a->proc) };
}

void
sim_args_unsupported (void *x, sim_int k)
{
  (void) x;
  sim_error ("parameter %" PRId64 " of a formal procedure is of a kind "
	     "that cannot be passed without an is clause", k + 1);
}

/* ---- The command line ------------------------------------------------- */

static int main_argc;
static char **main_argv;

sim_int
sim_argc (void)
{
  return main_argc;
}

sim_int
sim_argv (void)
{
  return (sim_int) (intptr_t) main_argv;
}

/* ---- sysenv: the command line and the environment, copied ------------ */

extern char **environ;

static sim_text
text_of (const char *s, size_t n)
{
  sim_text t = new_text ((sim_int) n);
  if (n > 0)
    memcpy (chars (t), s, n);
  return t;
}

sim_text
sim_sysenv_argument (sim_int i)
{
  if (i < 0 || i >= main_argc)
    sim_error ("sysenv: no command-line word %lld", (long long) i);
  return text_of (main_argv[i], strlen (main_argv[i]));
}

sim_int
sim_sysenv_envcount (void)
{
  sim_int n = 0;
  while (environ && environ[n])
    n++;
  return n;
}

/* Entry i of the environment, counted from 1 as the arrays holding it
   are; an entry without '=' is a name with an empty value.  */
static const char *
env_entry (sim_int i)
{
  if (i < 1 || i > sim_sysenv_envcount ())
    sim_error ("sysenv: no environment variable %lld", (long long) i);
  return environ[i - 1];
}

sim_text
sim_sysenv_envname (sim_int i)
{
  const char *e = env_entry (i);
  const char *eq = strchr (e, '=');
  return text_of (e, eq ? (size_t) (eq - e) : strlen (e));
}

sim_text
sim_sysenv_envvalue (sim_int i)
{
  const char *e = env_entry (i);
  const char *eq = strchr (e, '=');
  return eq ? text_of (eq + 1, strlen (eq + 1)) : SIM_NOTEXT;
}

/* ---- Environmental enquiries and timing ------------------------------- */

/* simid!!!site!!!OS!!!CPU!!!user!!!job!!!account!!!program: the host's
   name, its system and release, its machine, the user's login, the
   process, the user's number and the program as started.  */
sim_text
sim_simulaid (sim_text simid)
{
  struct utsname u;
  struct passwd *pw = getpwuid (getuid ());
  const char *user = pw ? pw->pw_name : "";
  const char *prog = main_argv && main_argv[0] ? main_argv[0] : "";
  char *buf;
  int n;
  sim_text t;
  if (uname (&u) != 0)
    memset (&u, 0, sizeof u);
#define SIMULAID_ARGS \
  (int) simid.length, (const char *) chars (simid), u.nodename, u.sysname, \
    u.release, u.machine, user, (long) getpid (), (long) getuid (), prog
  n = snprintf (NULL, 0, "%.*s!!!%s!!!%s %s!!!%s!!!%s!!!%ld!!!%ld!!!%s", SIMULAID_ARGS);
  buf = malloc ((size_t) n + 1);
  if (!buf)
    sim_error ("out of memory");
  snprintf (buf, (size_t) n + 1, "%.*s!!!%s!!!%s %s!!!%s!!!%s!!!%ld!!!%ld!!!%s", SIMULAID_ARGS);
#undef SIMULAID_ARGS
  t = text_of (buf, (size_t) n);
  free (buf);
  return t;
}

/* YYYY-MM-DD HH:MM:SS.ss, local time.  */
sim_text
sim_datetime (void)
{
  struct timespec ts;
  struct tm tm;
  char buf[64];
  size_t n;
  clock_gettime (CLOCK_REALTIME, &ts);
  localtime_r (&ts.tv_sec, &tm);
  n = strftime (buf, sizeof buf, "%Y-%m-%d %H:%M:%S", &tm);
  snprintf (buf + n, sizeof buf - n, ".%02ld", ts.tv_nsec / 10000000);
  return text_of (buf, strlen (buf));
}

sim_real
sim_cputime (void)
{
  struct timespec ts;
  clock_gettime (CLOCK_PROCESS_CPUTIME_ID, &ts);
  return ts.tv_sec + ts.tv_nsec * 1e-9;
}

sim_real
sim_clocktime (void)
{
  struct timespec ts;
  struct tm tm;
  clock_gettime (CLOCK_REALTIME, &ts);
  localtime_r (&ts.tv_sec, &tm);
  return tm.tm_hour * 3600.0 + tm.tm_min * 60.0 + tm.tm_sec + ts.tv_nsec * 1e-9;
}

/* ---- Calls from C ----------------------------------------------------- */

/* The procedure an external C procedure gets for a procedure parameter
   is a closure of a callback adapter, f (env, args, result), reading its
   parameters from args and storing its result in result.  */
typedef void (*callback_fn) (void *env, sim_callarg *args, sim_callarg *result);

sim_int sim_callarg_int (void *a, sim_int k) { return ((sim_callarg *) a)[k].i; }
sim_real sim_callarg_real (void *a, sim_int k) { return ((sim_callarg *) a)[k].r; }
bool sim_callarg_bool (void *a, sim_int k) { return ((sim_callarg *) a)[k].b; }
sim_char sim_callarg_char (void *a, sim_int k) { return ((sim_callarg *) a)[k].c; }
sim_text sim_callarg_text (void *a, sim_int k) { return ((sim_callarg *) a)[k].t; }
void sim_callresult_int (void *r, sim_int v) { ((sim_callarg *) r)->i = v; }
void sim_callresult_real (void *r, sim_real v) { ((sim_callarg *) r)->r = v; }
void sim_callresult_bool (void *r, bool v) { ((sim_callarg *) r)->b = v; }
void sim_callresult_char (void *r, sim_char v) { ((sim_callarg *) r)->c = v; }
void sim_callresult_text (void *r, sim_text v) { ((sim_callarg *) r)->t = v; }

cim_callback
cim_callback_new (cim_proc proc)
{
  struct cim_callback_s *cb;
  sim_check_entered ();
  cb = malloc (sizeof *cb);
  if (!cb)
    sim_error ("out of memory");
  cb->rt = sim_rt;
  memcpy (&cb->proc, &proc, sizeof cb->proc);
  cb->prev = NULL;
  cb->next = sim_callbacks;
  if (sim_callbacks)
    sim_callbacks->prev = cb;
  sim_callbacks = cb;
  return cb;
}

void
cim_callback_free (cim_callback cb)
{
  if (!cb)
    return;
  sim_check_owner (cb->rt, "a callback");
  if (cb->prev)
    cb->prev->next = cb->next;
  else
    sim_callbacks = cb->next;
  if (cb->next)
    cb->next->prev = cb->prev;
  free (cb);
}

/* Calls cb with the arguments fmt describes, giving its result.  The
   arguments live on this stack, where the collector sees their texts.  */
static sim_callarg
call_back (cim_callback cb, const char *fmt, va_list ap)
{
  size_t n = strlen (fmt);
  sim_callarg args[n ? n : 1];
  sim_callarg result;
  struct sim_pos pos = sim_pos;
  sim_check_owner (cb->rt, "a callback");
  memset (&result, 0, sizeof result);
  for (size_t k = 0; k < n; k++)
    switch (fmt[k])
      {
      case 'i':
	args[k].i = va_arg (ap, long);
	break;
      case 'r':
	args[k].r = va_arg (ap, double);
	break;
      case 'b':
	args[k].b = va_arg (ap, int) != 0;
	break;
      case 'c':
	args[k].c = (sim_char) va_arg (ap, int);
	break;
      case 't':
	args[k].t = sim_cstr_text (va_arg (ap, const char *));
	break;
      default:
	sim_error ("cim_call: unknown argument kind '%c' in \"%s\"", fmt[k], fmt);
      }
  ((callback_fn) cb->proc.fn) (cb->proc.env, args, &result);
  sim_pos = pos;
  return result;
}

void
cim_call (cim_callback cb, const char *fmt, ...)
{
  va_list ap;
  va_start (ap, fmt);
  call_back (cb, fmt, ap);
  va_end (ap);
}

long
cim_call_int (cim_callback cb, const char *fmt, ...)
{
  va_list ap;
  sim_callarg r;
  va_start (ap, fmt);
  r = call_back (cb, fmt, ap);
  va_end (ap);
  return r.i;
}

double
cim_call_real (cim_callback cb, const char *fmt, ...)
{
  va_list ap;
  sim_callarg r;
  va_start (ap, fmt);
  r = call_back (cb, fmt, ap);
  va_end (ap);
  return r.r;
}

int
cim_call_bool (cim_callback cb, const char *fmt, ...)
{
  va_list ap;
  sim_callarg r;
  va_start (ap, fmt);
  r = call_back (cb, fmt, ap);
  va_end (ap);
  return r.b;
}

int
cim_call_char (cim_callback cb, const char *fmt, ...)
{
  va_list ap;
  sim_callarg r;
  va_start (ap, fmt);
  r = call_back (cb, fmt, ap);
  va_end (ap);
  return r.c;
}

char *
cim_call_text (cim_callback cb, const char *fmt, ...)
{
  va_list ap;
  sim_callarg r;
  va_start (ap, fmt);
  r = call_back (cb, fmt, ap);
  va_end (ap);
  return r.t.obj ? sim_text_cstr (r.t) : NULL;
}

/* ---- C calling Simula --------------------------------------------------- */

sim_handle
sim_handle_new (sim_object *x)
{
  struct sim_handle_s *h;
  sim_check_entered ();
  if (!x)
    return NULL;
  h = malloc (sizeof *h);
  if (!h)
    sim_error ("out of memory");
  h->obj = x;
  h->rt = sim_rt;
  h->prev = NULL;
  h->next = sim_handles;
  if (sim_handles)
    sim_handles->prev = h;
  sim_handles = h;
  return h;
}

sim_object *
sim_handle_get (sim_handle h)
{
  if (!h)
    return NULL;
  sim_check_owner (h->rt, "a handle");
  return h->obj;
}

void
sim_handle_free (sim_handle h)
{
  if (!h)
    return;
  sim_check_owner (h->rt, "a handle");
  if (h->prev)
    h->prev->next = h->next;
  else
    sim_handles = h->next;
  if (h->next)
    h->next->prev = h->prev;
  free (h);
}

char *
sim_text_cstr_or_null (sim_text t)
{
  return t.obj ? sim_text_cstr (t) : NULL;
}

/* The environment's procedures making the system files and writing what
   is left in sysout (environment.sim), as the compiler names them.  */
void Simenv__simenv__start (void *env);
void Simenv__simenv__stop (void *env);

__thread struct sim_runtime *sim_rt;

void
sim_check_entered (void)
{
  if (!sim_rt)
    sim_error ("no Simula runtime on this thread: call sim_start or sim_runtime_enter first");
}

void
sim_check_owner (const struct sim_runtime *rt, const char *what)
{
  sim_check_entered ();
  if (rt != sim_rt)
    sim_error ("%s belongs to another Simula runtime than this thread works in", what);
}

static struct sim_runtime *
runtime_new (void)
{
  struct sim_runtime *rt = calloc (1, sizeof *rt);
  if (!rt)
    sim_error ("out of memory");
  rt->cur = &rt->main_ctx;
  rt->gc = sim_gc_new ();
  return rt;
}

/* Makes this thread work in rt, whose main stack ends at stack_top.  */
static void
runtime_bind (struct sim_runtime *rt, void *stack_top)
{
  if (sim_rt)
    sim_error ("this thread already works in a Simula runtime");
  if (__atomic_exchange_n (&rt->entered, true, __ATOMIC_ACQUIRE))
    sim_error ("the Simula runtime is already in use by another thread");
  rt->main_stack_top = stack_top;
  sim_rt = rt;
}

/* Like runtime_bind, but from a thread that works in another runtime, which
   the caller restores afterwards.  */
static void
runtime_bind_other (struct sim_runtime *rt, void *stack_top)
{
  struct sim_runtime *outer = sim_rt;
  sim_rt = NULL;
  if (__atomic_exchange_n (&rt->entered, true, __ATOMIC_ACQUIRE))
    {
      sim_rt = outer;
      sim_error ("the Simula runtime is in use by a thread");
    }
  rt->main_stack_top = stack_top;
  sim_rt = rt;
}

void
sim_runtime_enter_at (struct sim_runtime *rt, void *stack_top)
{
  runtime_bind (rt, stack_top);
}

const char *
sim_runtime_error (sim_runtime *rt)
{
  return __atomic_load_n (&rt->failed, __ATOMIC_ACQUIRE) ? rt->error : NULL;
}

static void runtime_free (void);

void
sim_runtime_free_at (sim_runtime *rt, void *stack_top)
{
  struct sim_runtime *outer = sim_rt;
  if (sim_runtime_error (rt))
    {
      sim_rt = rt;
      runtime_free ();
    }
  else
    {
      runtime_bind_other (rt, stack_top);
      sim_stop ();
    }
  sim_rt = outer;
}

void
sim_runtime_leave (void)
{
  struct sim_runtime *rt = sim_rt;
  sim_check_entered ();
  if (rt->cur != &rt->main_ctx)
    sim_error ("sim_runtime_leave called from inside a coroutine");
  sim_rt = NULL;
  __atomic_store_n (&rt->entered, false, __ATOMIC_RELEASE);
}

struct sim_runtime *
sim_runtime_current (void)
{
  return sim_rt;
}

/* Frees the runtime this thread works in, and leaves it.  */
static void
runtime_free (void)
{
  struct sim_runtime *rt = sim_rt;
  sim_gc_free (rt->gc);
  for (int i = 0; i < rt->stack_cache_n; i++)
    munmap (rt->stack_cache[i], stack_size () + (size_t) sysconf (_SC_PAGESIZE));
  while (rt->handles)
    sim_handle_free (rt->handles);
  while (rt->callbacks)
    cim_callback_free (rt->callbacks);
  free (rt->modules);
  sim_rt = NULL;
  free (rt);
}

struct sim_runtime *
sim_start_at (int argc, char **argv, void *stack_top)
{
  struct sim_runtime *rt;
  if (sim_rt)
    sim_error ("sim_start called on a thread that already works in a Simula runtime");
  sim_init (argc, argv);
  rt = runtime_new ();
  runtime_bind (rt, stack_top);
  Simenv__simenv__start (NULL);
  return rt;
}

void
sim_stop (void)
{
  sim_check_entered ();
  Simenv__simenv__stop (NULL);
  fflush (stdout);
  sim_gc_report ();
  runtime_free ();
}

/* ---- Starting up ------------------------------------------------------- */

void
sim_init (int argc, char **argv)
{
  const char *slash;
  main_argc = argc;
  main_argv = argv;
  if (argv && argv[0])
    {
      slash = strrchr (argv[0], '/');
      program_name = slash ? slash + 1 : argv[0];
    }
}

int
sim_main (void (*main_block) (void))
{
  runtime_bind (runtime_new (), __builtin_frame_address (0));
  main_block ();
  fflush (stdout);
  sim_gc_report ();
  return 0;
}
