#include <stdio.h>
#include <stdlib.h>
#include <cim-callback.h>

/* Handlers registered by Simula, called later by fire.  */
static cim_callback handlers[8];
static int nhandlers;

void on_event (cim_proc p)
{
  handlers[nhandlers++] = cim_callback_new (p);
}

void fire (long kind)
{
  for (int i = 0; i < nhandlers; i++)
    cim_call (handlers[i], "itrbc", kind, "an event", 1.5 * kind, (int) (kind % 2), 'a' + (int) kind);
}

void forget (void)
{
  for (int i = 0; i < nhandlers; i++)
    cim_callback_free (handlers[i]);
  nhandlers = 0;
}

/* Typed results.  */
int apply_bool (cim_proc p, long x)
{
  cim_callback cb = cim_callback_new (p);
  int r = cim_call_bool (cb, "i", x);
  cim_callback_free (cb);
  return r;
}

int apply_char (cim_proc p, int c)
{
  cim_callback cb = cim_callback_new (p);
  int r = cim_call_char (cb, "c", c);
  cim_callback_free (cb);
  return r;
}

long apply_int (cim_proc p, long x)
{
  cim_callback cb = cim_callback_new (p);
  long r = cim_call_int (cb, "i", x);
  cim_callback_free (cb);
  return r;
}

double apply_real (cim_proc p, double x)
{
  cim_callback cb = cim_callback_new (p);
  double r = cim_call_real (cb, "r", x);
  cim_callback_free (cb);
  return r;
}

void show_text (cim_proc p)
{
  cim_callback cb = cim_callback_new (p);
  char *s = cim_call_text (cb, "t", "hello from C");
  printf ("C got [%s]\n", s ? s : "(notext)");
  fflush (stdout);
  free (s);
  cim_callback_free (cb);
}
