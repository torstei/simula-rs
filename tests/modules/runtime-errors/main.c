/* A run-time error in a runtime on a thread of its own ends that thread, not
   the process; the error is read back and the runtime freed from outside.  */
#include <pthread.h>
#include <stdio.h>
#include <string.h>
#include "fails.h"

enum what { PLAIN, DEEP, COROUTINE, USER, NONE };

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

int
main (void)
{
  const char *names[] = { "plain", "deep", "in a coroutine", "error procedure", "no error" };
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
	      sim_runtime_reclaim (j.rt);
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
	  sim_runtime_reclaim (j.rt);
	}
    }
  printf ("%d failed runtimes reclaimed\n", failed);
  return 0;
}
