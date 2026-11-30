#include <cim-callback.h>

static cim_callback handlers[4];
static int n;

void on_tick (cim_proc p)
{
  handlers[n++] = cim_callback_new (p);
}

void tick (long k)
{
  for (int i = 0; i < n; i++)
    cim_call (handlers[i], "i", k);
}
