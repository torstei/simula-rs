/* simrt.c -- run-time system for compiled Simula.  */

#include "simrt.h"

#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define IMAGE_LENGTH 80
#define NUMBUF 400

/* ---- Errors ----------------------------------------------------------- */

static const char *program_name = "simula";

void
sim_error (const char *fmt, ...)
{
  va_list ap;
  fflush (stdout);
  fprintf (stderr, "%s: run-time error: ", program_name);
  va_start (ap, fmt);
  vfprintf (stderr, fmt, ap);
  va_end (ap);
  fputc ('\n', stderr);
  exit (1);
}

void
sim_warning (const char *fmt, ...)
{
  va_list ap;
  fflush (stdout);
  fprintf (stderr, "%s: warning: ", program_name);
  va_start (ap, fmt);
  vfprintf (stderr, fmt, ap);
  va_end (ap);
  fputc ('\n', stderr);
}

void
sim_user_error (sim_text t)
{
  fflush (stdout);
  fprintf (stderr, "%s: error: ", program_name);
  if (t.obj)
    fwrite (t.obj->chars + t.start, 1, t.length, stderr);
  fputc ('\n', stderr);
  exit (1);
}

/* ---- Memory ---------------------------------------------------------- */

void *
sim_alloc (size_t size, const uint32_t *ref_offsets)
{
  void *p = calloc (1, size);
  (void) ref_offsets;
  if (!p)
    sim_error ("out of memory");
  return p;
}

/* ---- Objects and classes ------------------------------------------- */

sim_object *
sim_new (const sim_class *cls)
{
  sim_object *o = sim_alloc (cls->size, cls->ref_offsets);
  o->cls = cls;
  o->state = SIM_ATTACHED;
  return o;
}

void
sim_run_bodies (sim_object *obj)
{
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
  return (sim_text) { obj, 0, (uint32_t) n, 1 };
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
  t.pos = 1;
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
  t.pos = 1;
  return t;
}

sim_int sim_t_length (sim_text t) { return t.length; }
sim_int sim_t_pos (sim_text t) { return t.pos; }
sim_int sim_t_start (sim_text t) { return t.start + 1; }
bool sim_t_more (sim_text t) { return t.pos <= t.length; }
bool sim_t_constant (sim_text t) { return !t.obj || t.obj->konst; }

sim_text
sim_t_main (sim_text t)
{
  if (!t.obj)
    return SIM_NOTEXT;
  return (sim_text) { t.obj, 0, t.obj->size, 1 };
}

sim_text
sim_t_sub (sim_text t, sim_int i, sim_int n)
{
  if (i < 1 || n < 0 || i + n - 1 > (sim_int) t.length)
    sim_error ("sub: (%lld, %lld) is outside a text of length %u",
	       (long long) i, (long long) n, t.length);
  if (n == 0)
    return SIM_NOTEXT;
  return (sim_text) { t.obj, t.start + (uint32_t) i - 1, (uint32_t) n, 1 };
}

sim_text
sim_t_strip (sim_text t)
{
  uint32_t n = t.length;
  while (n > 0 && chars (t)[n - 1] == ' ')
    n--;
  if (n == 0)
    return SIM_NOTEXT;
  return (sim_text) { t.obj, t.start, n, 1 };
}

void
sim_t_setpos (sim_text *t, sim_int i)
{
  t->pos = (i < 1 || i > (sim_int) t->length + 1) ? t->length + 1 : (uint32_t) i;
}

sim_char
sim_t_getchar (sim_text *t)
{
  if (t->pos > t->length)
    sim_error ("getchar: pos is past the end of the text");
  return chars (*t)[t->pos++ - 1];
}

void
sim_t_putchar (sim_text *t, sim_char c)
{
  writable (t, "putchar");
  if (t->pos > t->length)
    sim_error ("putchar: pos is past the end of the text");
  chars (*t)[t->pos++ - 1] = c;
}

/* Right-justifies s in t, or fills t with asterisks if it does not fit.  */
static void
put_right (sim_text *t, const char *s, const char *who)
{
  size_t l = strlen (s);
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
  t->pos = t->length + 1;
}

static void
fmt_int (char *buf, sim_int i)
{
  snprintf (buf, NUMBUF, "%lld", (long long) i);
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
  e = strchr (cs, 'e');
  *e = '&';
  /* Exponents get at least three digits.  */
  elen = strlen (e + 2);
  if (elen < 3)
    {
      memmove (e + 2 + (3 - elen), e + 2, elen + 1);
      memset (e + 2, '0', 3 - elen);
    }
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
      if (*i < n && (s[*i] == '.' || s[*i] == ',') && k < NUMBUF - 8)
	{
	  buf[k++] = '.';
	  (*i)++;
	  while (*i < n && s[*i] >= '0' && s[*i] <= '9' && k < NUMBUF - 8)
	    {
	      buf[k++] = s[(*i)++];
	      digits = true;
	    }
	}
      if (*i < n && (s[*i] == '&' || s[*i] == 'e' || s[*i] == 'E'))
	{
	  if (!digits)
	    buf[k++] = '1', digits = true;
	  buf[k++] = 'e';
	  (*i)++;
	  if (*i < n && s[*i] == '&')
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

sim_int
sim_t_getint (sim_text *t)
{
  uint32_t i = 0;
  sim_int v = 0;
  if (!scan_number (chars (*t), t->length, &i, false, &v, NULL))
    sim_error ("getint: no integer item found");
  t->pos = i + 1;
  return v;
}

sim_real
sim_t_getreal (sim_text *t)
{
  uint32_t i = 0;
  sim_real v = 0;
  if (!scan_number (chars (*t), t->length, &i, true, NULL, &v))
    sim_error ("getreal: no real item found");
  t->pos = i + 1;
  return v;
}

/* ---- sysout ------------------------------------------------------------ */

static sim_char out_image[IMAGE_LENGTH];
static uint32_t out_pos = 1;

void
sim_outimage (void)
{
  uint32_t n = IMAGE_LENGTH;
  while (n > 0 && out_image[n - 1] == ' ')
    n--;
  fwrite (out_image, 1, n, stdout);
  fputc ('\n', stdout);
  memset (out_image, ' ', IMAGE_LENGTH);
  out_pos = 1;
}

void
sim_outchar (sim_char c)
{
  if (out_pos > IMAGE_LENGTH)
    sim_outimage ();
  out_image[out_pos++ - 1] = c;
}

void
sim_outtext (sim_text t)
{
  if (out_pos > 1 && t.length > IMAGE_LENGTH - out_pos + 1)
    sim_outimage ();
  for (uint32_t i = 0; i < t.length; i++)
    sim_outchar (chars (t)[i]);
}

/* Places s in a field of width w: right-justified for w > 0, left for
   w < 0, exactly as long as s for w = 0.  */
static void
out_field (const char *s, sim_int w, const char *who)
{
  sim_int l = strlen (s);
  sim_int width = w == 0 ? l : w < 0 ? -w : w;
  sim_char *f;
  if (width > IMAGE_LENGTH)
    sim_error ("%s: field width %lld is wider than the image", who, (long long) width);
  if (out_pos + width - 1 > IMAGE_LENGTH)
    sim_outimage ();
  f = out_image + out_pos - 1;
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
  out_pos += width;
}

void
sim_outint (sim_int i, sim_int w)
{
  char buf[NUMBUF];
  fmt_int (buf, i);
  out_field (buf, w, "outint");
}

void
sim_outfix (sim_real r, sim_int n, sim_int w)
{
  char buf[NUMBUF];
  fmt_fix (buf, r, n, "outfix");
  out_field (buf, w, "outfix");
}

void
sim_outreal (sim_real r, sim_int n, sim_int w)
{
  char buf[NUMBUF];
  fmt_real (buf, r, n, "outreal");
  out_field (buf, w, "outreal");
}

/* ---- sysin -------------------------------------------------------------- */

static sim_char in_image[IMAGE_LENGTH];
static uint32_t in_pos = IMAGE_LENGTH + 1;
static bool in_endfile = false;

void
sim_inimage (void)
{
  int c;
  uint32_t n = 0;
  if (in_endfile)
    sim_error ("inimage: end of file");
  memset (in_image, ' ', IMAGE_LENGTH);
  c = getchar ();
  if (c == EOF)
    {
      in_endfile = true;
      in_image[0] = 25;		/* !25!, the end-of-file mark */
      in_pos = 1;
      return;
    }
  while (c != EOF && c != '\n')
    {
      if (n >= IMAGE_LENGTH)
	sim_error ("inimage: line longer than the image");
      in_image[n++] = c;
      c = getchar ();
    }
  in_pos = 1;
}

sim_char
sim_inchar (void)
{
  if (in_pos > IMAGE_LENGTH)
    sim_inimage ();
  return in_image[in_pos++ - 1];
}

bool
sim_lastitem (void)
{
  for (;;)
    {
      if (in_endfile)
	return true;
      if (in_pos > IMAGE_LENGTH)
	sim_inimage ();
      else if (in_image[in_pos - 1] == ' ' || in_image[in_pos - 1] == '\t')
	in_pos++;
      else
	return in_endfile;
    }
}

static void
in_number (bool real, sim_int *iv, sim_real *rv, const char *who)
{
  uint32_t i;
  if (sim_lastitem ())
    sim_error ("%s: end of file", who);
  i = in_pos - 1;
  if (!scan_number (in_image, IMAGE_LENGTH, &i, real, iv, rv))
    sim_error ("%s: no number item found", who);
  in_pos = i + 1;
}

sim_int
sim_inint (void)
{
  sim_int v = 0;
  in_number (false, &v, NULL, "inint");
  return v;
}

sim_real
sim_inreal (void)
{
  sim_real v = 0;
  in_number (true, NULL, &v, "inreal");
  return v;
}

sim_text
sim_intext (sim_int n)
{
  sim_text t = sim_blanks (n);
  for (sim_int i = 0; i < n; i++)
    chars (t)[i] = sim_inchar ();
  return t;
}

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

/* ---- Starting up ------------------------------------------------------- */

void
sim_init (int argc, char **argv)
{
  const char *slash;
  (void) argc;
  if (argv && argv[0])
    {
      slash = strrchr (argv[0], '/');
      program_name = slash ? slash + 1 : argv[0];
    }
  memset (out_image, ' ', IMAGE_LENGTH);
}

int
sim_main (void (*main_block) (void))
{
  main_block ();
  if (out_pos > 1)
    sim_outimage ();
  fflush (stdout);
  return 0;
}
