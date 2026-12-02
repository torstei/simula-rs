/* A run-time error in a runtime on a thread of its own ends that thread, not
   the process; the error is read back and the runtime freed from outside.  */
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include "fails.h"
#include "sim-lookup.h"

enum what { PLAIN, DEEP, COROUTINE, USER, ARRAY_KIND, ARRAY_TYPE, NONE };

struct job
{
  enum what what;
  sim_runtime *rt;
  long result;
};

static void *
worker (void *arg)
{
  struct job *j = arg;
  j->rt = sim_start (0, NULL);
  switch (j->what)
    {
    case PLAIN: fails_touch (); break;
    case DEEP: fails_deep (3000); break;
    case COROUTINE: fails_wake (); break;
    case USER: fails_complain (); break;
    case ARRAY_KIND:
      sim_runtime_add_module (j->rt, &fails__module);
      sim_call_proc (j->rt, sim_find_proc (j->rt, "total"),
		     (sim_value[]) { sim_array_value (SIM_X_REAL, 1, (sim_int[]) { 1, 1 }, (sim_real[]) { 1 }) }, 1);
      break;
    case ARRAY_TYPE:
      sim_runtime_add_module (j->rt, &fails__module);
      sim_call_proc (j->rt, sim_find_proc (j->rt, "names"),
		     (sim_value[]) { sim_array_value (SIM_X_INT, 1, (sim_int[]) { 1, 1 }, (sim_int[]) { 1 }) }, 1);
      break;
    case NONE: j->result = fails_fine (41); break;
    }
  j->result = fails_fine (1);
  sim_stop ();
  return NULL;
}

/* The message without the source position, which depends on how the test is built.  */
static const char *
message (const char *full)
{
  const char *at = strstr (full, ": run-time error: ");
  if (!at)
    at = strstr (full, ": error: ");
  return at ? at + 2 : full;
}

/* A runtime a thread has left idle, freed from outside.  */
static void *
idle (void *arg)
{
  struct job *j = arg;
  j->rt = sim_start (0, NULL);
  j->result = fails_fine (6);
  sim_runtime_leave ();
  return NULL;
}

int
main (void)
{
  /* The host works in a runtime of its own while it frees the others.  */
  sim_runtime *own = sim_start (0, NULL);

  const char *names[] = { "plain", "deep", "in a coroutine", "error procedure", "wrong array elements", "array of text", "no error" };
  for (int round = 0; round < 2; round++)
    {
      for (enum what w = PLAIN; w <= NONE; w++)
	{
	  struct job j = { w, NULL, 0 };
	  pthread_t t;
	  pthread_create (&t, NULL, worker, &j);
	  pthread_join (t, NULL);
	  const char *err = sim_runtime_error (j.rt);
	  if (round == 0)
	    {
	      printf ("%s: %s\n", names[w], err ? message (err) : "finished");
	    }
	  if (err)
	    {
	      sim_runtime_free (j.rt);
	    }
	}
    }
  /* Many failures in turn.  */
  int failed = 0;
  for (int i = 0; i < 500; i++)
    {
      struct job j = { COROUTINE, NULL, 0 };
      pthread_t t;
      pthread_create (&t, NULL, worker, &j);
      pthread_join (t, NULL);
      if (sim_runtime_error (j.rt))
	{
	  failed++;
	  sim_runtime_free (j.rt);
	}
    }
  printf ("%d failed runtimes freed\n", failed);
  struct job j = { NONE, NULL, 0 };
  pthread_t t;
  pthread_create (&t, NULL, idle, &j);
  pthread_join (t, NULL);
  printf ("idle runtime: %s, result %ld\n", sim_runtime_error (j.rt) ? "failed" : "no error", j.result);
  sim_runtime_free (j.rt);
  printf ("own runtime still works: %ld\n", fails_fine (9));
  sim_stop ();
  (void) own;
  return 0;
}
