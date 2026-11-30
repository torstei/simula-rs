/* Called from the Simula program; calls what module tally exports.  */
#include "tally.h"

void
visit (long n)
{
  sim_handle t = tally_tally_new ();
  for (long i = 1; i <= n; i++)
    {
      tally_tally_add (t, i);
    }
  tally_note (tally_tally_total (t) == n * (n + 1) / 2 ? "sum right" : "sum wrong");
  sim_handle_free (t);
}
