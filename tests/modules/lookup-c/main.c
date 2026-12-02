/* A C program finding and calling Simula's classes and procedures by name.  */
#include <stdio.h>
#include <stdlib.h>
#include "sim-lookup.h"
#include "zoo.h"
#include "vectors.h"

int
main (int argc, char **argv)
{
  static const sim_module *const modules[] = { &zoo__module, &vectors__module, NULL };
  sim_runtime *rt = sim_start_with (argc, argv, sim_modules_array (modules));

  const sim_xproc *twice = sim_find_proc (rt, "twice");
  printf ("twice(21) = %ld\n", (long) sim_call_proc (rt, twice, (sim_value[]) { sim_int_value (21) }, 1).i);
  printf ("area = %.1f\n", sim_call_proc (rt, sim_find_proc (rt, "AREA"),
				       (sim_value[]) { sim_real_value (2.5), sim_real_value (4) }, 2).r);
  printf ("bigger(3, 9): %d\n", sim_call_proc (rt, sim_find_proc (rt, "zoo.bigger"),
					     (sim_value[]) { sim_int_value (3), sim_int_value (9) }, 2).b);
  sim_value g = sim_call_proc (rt, sim_find_proc (rt, "greet"), (sim_value[]) { sim_text_value ("world") }, 1);
  printf ("%s\n", g.t);
  free ((char *) g.t);
  printf ("first: %c\n", sim_call_proc (rt, sim_find_proc (rt, "first"), (sim_value[]) { sim_text_value ("xyz") }, 1).c);
  printf ("no such procedure: %s\n", sim_find_proc (rt, "nothing") ? "found" : "none");

  const sim_xclass *animal = sim_find_class (rt, "animal");
  const sim_xclass *dog = sim_find_class (rt, "Dog");
  sim_handle rex = sim_create_instance (rt, dog, (sim_value[]) { sim_text_value ("Rex"), sim_int_value (4), sim_int_value (3) }, 3);
  sim_handle tom = sim_create_instance (rt, animal, (sim_value[]) { sim_text_value ("Tom"), sim_int_value (4) }, 2);

  /* Methods of the class and of its prefix; a virtual by the object's class.  */
  sim_value d = sim_call_method (rt, rex, sim_find_method (rt, dog, "describe", 0), NULL, 0);
  printf ("describe: %s, legs %ld, tricks %ld\n", d.t,
	  (long) sim_call_method (rt, rex, sim_find_method (rt, dog, "countlegs", 0), NULL, 0).i,
	  (long) sim_call_method (rt, rex, sim_find_method (rt, dog, "trickcount", 0), NULL, 0).i);
  free ((char *) d.t);
  sim_call_method (rt, rex, sim_find_method (rt, animal, "speak", 0), NULL, 0);
  sim_call_method (rt, tom, sim_find_method (rt, animal, "speak", 0), NULL, 0);
  printf ("trickcount on an animal's class: %s\n", sim_find_method (rt, animal, "trickcount", 0) ? "found" : "none");

  /* Objects as parameters and results.  */
  sim_call_method (rt, rex, sim_find_method (rt, dog, "befriend", 0), (sim_value[]) { sim_ref_value (tom) }, 1);
  sim_value f = sim_call_method (rt, rex, sim_find_method (rt, dog, "bestfriend", 0), NULL, 0);
  sim_value fd = sim_call_method (rt, f.h, sim_find_method (rt, animal, "describe", 0), NULL, 0);
  printf ("best friend: %s\n", fd.t);
  free ((char *) fd.t);
  sim_handle_free (f.h);
  sim_call_method (rt, rex, sim_find_method (rt, dog, "rename", 0), (sim_value[]) { sim_text_value ("Max") }, 1);

  /* Attributes, and the protected one only when allowed.  */
  const sim_xattr *w = sim_find_attr (rt, dog, "weight", 0);
  sim_set_attr (rt, rex, w, sim_real_value (31.5));
  printf ("weight %.1f\n", sim_get_attr (rt, rex, w).r);
  sim_set_attr (rt, rex, sim_find_attr (rt, dog, "tame", 0), sim_bool_value (1));
  sim_set_attr (rt, rex, sim_find_attr (rt, dog, "initial", 0), sim_char_value ('R'));
  printf ("tame %d, initial %c\n", sim_get_attr (rt, rex, sim_find_attr (rt, dog, "tame", 0)).b,
	  sim_get_attr (rt, rex, sim_find_attr (rt, dog, "initial", 0)).c);
  sim_value n = sim_get_attr (rt, rex, sim_find_attr (rt, dog, "nick", 0));
  printf ("nick %s, tricks %ld\n", n.t, (long) sim_get_attr (rt, rex, sim_find_attr (rt, dog, "tricks", 0)).i);
  free ((char *) n.t);
  printf ("secret without leave: %s\n", sim_find_attr (rt, dog, "secret", 0) ? "found" : "none");
  const sim_xattr *secret = sim_find_attr (rt, dog, "secret", SIM_X_PROTECTED);
  printf ("secret with leave: %ld\n", (long) sim_get_attr (rt, rex, secret).i);
  sim_value fr = sim_get_attr (rt, rex, sim_find_attr (rt, dog, "friend", 0));
  printf ("friend is an animal: %s\n", sim_class_of (rt, fr.h) == animal ? "yes" : "no");
  sim_handle_free (fr.h);

  /* What the description says of something not passable yet.  */
  const sim_xproc *sum = sim_find_proc (rt, "sum");
  printf ("sum: %u parameter, kind %d, thunk %s\n", (unsigned) sum->nparams, sum->params[0].type.kind,
	  sum->thunk ? "yes" : "no");

  /* The same through an argument list and a result, which are reused.  */
  sim_arglist *al = sim_arglist_new ();
  sim_result *res = sim_result_new ();
  printf ("empty result kind %u\n", sim_result_kind (res));
  sim_arglist_int (al, 8);
  sim_call_proc_with (rt, twice, al, res);
  printf ("twice(8) = %ld, kind %u\n", (long) sim_result_int (res), sim_result_kind (res));
  sim_arglist_clear (al);
  sim_arglist_text (al, "list");
  sim_call_proc_with (rt, sim_find_proc (rt, "greet"), al, res);
  printf ("%s\n", sim_result_text (res));
  sim_arglist_clear (al);
  sim_arglist_text (al, "Pip");
  sim_arglist_int (al, 2);
  sim_arglist_int (al, 1);
  sim_handle pip = sim_create_instance_with (rt, dog, al);
  sim_arglist_clear (al);
  sim_call_method_with (rt, pip, sim_find_method (rt, dog, "describe", 0), al, res);
  printf ("%s\n", sim_result_text (res));
  sim_arglist_text (al, "Bit");
  sim_call_method_with (rt, pip, sim_find_method (rt, dog, "rename", 0), al, res);
  printf ("rename result kind %u\n", sim_result_kind (res));
  sim_arglist_clear (al);
  sim_arglist_ref (al, tom);
  sim_call_method_with (rt, pip, sim_find_method (rt, dog, "befriend", 0), al, res);
  sim_arglist_clear (al);
  sim_call_method_with (rt, pip, sim_find_method (rt, dog, "bestfriend", 0), al, res);
  sim_handle pal = sim_result_ref (res);
  sim_call_method_with (rt, pal, sim_find_method (rt, animal, "describe", 0), al, res);
  printf ("best friend: %s\n", sim_result_text (res));
  sim_handle_free (pal);
  sim_arglist_real (al, 12.25);
  sim_set_attr_with (rt, pip, w, al);
  sim_get_attr_with (rt, pip, w, res);
  printf ("weight %.2f\n", sim_result_real (res));
  sim_arglist_clear (al);
  printf ("arguments held: %u\n", sim_arglist_count (al));
  sim_handle_free (pip);

  /* Arrays: copied in, and copied back when passed by reference.  */
  sim_int ia[] = { 3, 5, 7 };
  printf ("isum %ld\n", (long) sim_call_proc (rt, sim_find_proc (rt, "isum"),
					    (sim_value[]) { sim_array_value (SIM_X_INT, 1, (sim_int[]) { 1, 3 }, ia) }, 1).i);
  sim_real xs[] = { 1.5, 2, 3 };
  sim_call_proc (rt, sim_find_proc (rt, "scale"),
		 (sim_value[]) { sim_array_value (SIM_X_REAL, 1, (sim_int[]) { 0, 2 }, xs), sim_real_value (2) }, 2);
  printf ("scaled %.1f %.1f %.1f\n", xs[0], xs[1], xs[2]);
  printf ("rtotal %.1f, then %.1f %.1f %.1f\n",
	  sim_call_proc (rt, sim_find_proc (rt, "rtotal"),
			 (sim_value[]) { sim_array_value (SIM_X_REAL, 1, (sim_int[]) { 0, 2 }, xs) }, 1).r,
	  xs[0], xs[1], xs[2]);
  bool flags[] = { true, false, true, true };
  sim_call_proc (rt, sim_find_proc (rt, "invert"),
		 (sim_value[]) { sim_array_value (SIM_X_BOOL, 1, (sim_int[]) { -1, 2 }, flags) }, 1);
  printf ("inverted %d %d %d %d\n", flags[0], flags[1], flags[2], flags[3]);
  sim_char word[] = { 'a', 'b', 'c', 'd', 'e' };
  sim_call_proc (rt, sim_find_proc (rt, "reverse"),
		 (sim_value[]) { sim_array_value (SIM_X_CHAR, 1, (sim_int[]) { 1, 5 }, word) }, 1);
  printf ("reversed %c%c%c%c%c\n", word[0], word[1], word[2], word[3], word[4]);
  sim_int grid[2][3];
  sim_call_proc (rt, sim_find_proc (rt, "fill"),
		 (sim_value[]) { sim_array_value (SIM_X_INT, 2, (sim_int[]) { 1, 2, 5, 7 }, grid) }, 1);
  printf ("grid %ld %ld %ld / %ld %ld %ld\n", (long) grid[0][0], (long) grid[0][1], (long) grid[0][2],
	  (long) grid[1][0], (long) grid[1][1], (long) grid[1][2]);

  /* Through a list and a result, with an array attribute read and assigned.  */
  const sim_xclass *bag = sim_find_class (rt, "bag");
  sim_arglist_clear (al);
  sim_handle b = sim_create_instance_with (rt, bag, al);
  sim_arglist_int (al, 2);
  sim_call_method_with (rt, b, sim_find_method (rt, bag, "bump", 0), al, res);
  sim_call_method_with (rt, b, sim_find_method (rt, bag, "bump", 0), al, res);
  sim_arglist_clear (al);
  sim_get_attr_with (rt, b, sim_find_attr (rt, bag, "counts", 0), res);
  printf ("counts: kind %u of %u, %u dimension, %ld:%ld, %ld elements:", sim_result_kind (res),
	  sim_result_array_elem (res), sim_result_array_dims (res), (long) sim_result_array_lower (res, 1),
	  (long) sim_result_array_upper (res, 1), (long) sim_result_array_count (res));
  for (sim_int i = 0; i < sim_result_array_count (res); i++)
    printf (" %ld", (long) sim_result_array_int (res, i));
  printf ("\n");
  sim_real ws[] = { 0.5, 1.5, 2.5 };
  sim_arglist_array1 (al, SIM_X_REAL, 0, 2, ws);
  sim_set_attr_with (rt, b, sim_find_attr (rt, bag, "weights", 0), al);
  ws[1] = 99;
  sim_get_attr_with (rt, b, sim_find_attr (rt, bag, "weights", 0), res);
  printf ("weights %.1f %.1f %.1f\n", sim_result_array_real (res, 0), sim_result_array_real (res, 1), sim_result_array_real (res, 2));
  sim_arglist_clear (al);
  sim_int ib[] = { 4, 4, 4 };
  sim_arglist_array1 (al, SIM_X_INT, 1, 3, ib);
  sim_call_proc_with (rt, sim_find_proc (rt, "isum"), al, res);
  printf ("isum through a list %ld\n", (long) sim_result_int (res));
  sim_handle_free (b);
  sim_arglist_free (al);
  sim_result_free (res);

  sim_handle_free (rex);
  sim_handle_free (tom);
  sim_stop ();
  return 0;
}
