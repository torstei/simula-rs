/* A C program using what modules bank and things export.  */
#include <stdio.h>
#include <stdlib.h>
#include "bank.h"
#include "things.h"

int
main (int argc, char **argv)
{
  sim_start (argc, argv);

  printf ("square(7) = %ld\n", bank_square (7));
  bank_report ("from C");
  sim_handle a = bank_account_new ("Ada", 100.0);
  bank_account_deposit (a, 25.5);
  printf ("balance %.2f\n", bank_account_current (a));
  char *holder = bank_account_holder (a);
  printf ("holder %s\n", holder);
  free (holder);
  bank_account_describe (a);
  sim_handle s = bank_savings_new ("Bob", 10.0, 2.5);
  bank_account_describe (s);
  sim_handle_free (a);
  sim_handle_free (s);

  /* Objects held by handles survive collections; others go.  */
  sim_handle first = things_chain (5);
  for (int round = 0; round < 200; round++)
    {
      sim_handle_free (things_chain (20));
    }
  for (sim_handle x = first; x;)
    {
      sim_handle next = things_node_follow (x);
      printf ("%c%s ", things_node_initial (x), things_node_big (x) ? "!" : "");
      sim_handle_free (x);
      x = next;
    }
  printf ("\n");
  sim_handle n11 = things_node_new (11), n12 = things_node_new (12);
  things_node_link (n11, n12);
  sim_handle_free (n12);
  sim_handle_free (things_chain (300));
  sim_handle f = things_node_follow (n11);
  printf ("next is big: %d\n", things_node_big (f));
  printf ("no next: %s\n", things_node_follow (f) == NULL ? "yes" : "no");

  /* A detached object, resumed from C.  */
  sim_handle c = things_counter_new ();
  for (int i = 0; i < 5; i++)
    {
      things_advance (c);
    }
  printf ("counter %ld\n", things_counter_total (c));

  sim_stop ();
  return 0;
}
