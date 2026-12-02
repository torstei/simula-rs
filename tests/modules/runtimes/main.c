/* Several Simula runtimes in one process: one per thread at once, and one
   handed from thread to thread.  */
#include <pthread.h>
#include <stdio.h>
#include "work.h"

#define THREADS 4

struct job
{
  long checks[3];
  long total;
};

static void *
worker (void *arg)
{
  struct job *j = arg;
  sim_start (0, NULL);
  sim_handle c = work_counter_new ();
  for (int round = 0; round < 20; round++)
    {
      work_advance (c);
      j->total += work_churn (30000);
    }
  j->checks[0] = work_counter_total (c);
  sim_handle_free (c);
  j->checks[1] = work_churn (1999);
  sim_stop ();
  return NULL;
}

static sim_runtime *shared;
static sim_handle shared_counter;

static void *
takeover (void *arg)
{
  (void) arg;
  sim_runtime_enter (shared);
  work_advance (shared_counter);
  work_advance (shared_counter);
  work_churn (30000);
  sim_runtime_leave ();
  return NULL;
}

int
main (int argc, char **argv)
{
  pthread_t t[THREADS], other;
  struct job jobs[THREADS] = { { { 0 }, 0 } };

  /* A runtime that is idle while others run.  */
  shared = sim_start (argc, argv);
  shared_counter = work_counter_new ();
  work_advance (shared_counter);
  sim_runtime_leave ();

  for (int i = 0; i < THREADS; i++)
    pthread_create (&t[i], NULL, worker, &jobs[i]);
  for (int i = 0; i < THREADS; i++)
    pthread_join (t[i], NULL);
  for (int i = 0; i < THREADS; i++)
    printf ("thread %d: counter %ld, same as thread 0: %s\n", i, jobs[i].checks[0],
	    jobs[i].total == jobs[0].total && jobs[i].checks[1] == jobs[0].checks[1] ? "yes" : "no");

  pthread_create (&other, NULL, takeover, NULL);
  pthread_join (other, NULL);
  sim_runtime_enter (shared);
  work_advance (shared_counter);
  printf ("shared counter %ld\n", work_counter_total (shared_counter));
  sim_handle_free (shared_counter);
  sim_stop ();
  return 0;
}
