/* Glue for a Simula class that owns another Simula runtime.  The runtime
   lives on a thread of its own, so the calling thread and its runtime are
   never entered: each call is handed to that thread, which makes it, and
   the caller waits.  Simula cannot pass structs, so everything it holds
   here is an integer: the runtime, the classes, procedures and attributes
   found in it, and the argument list and result it keeps for its calls.  */
#include <pthread.h>
#include <stdbool.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>
#include "sim-lookup.h"
#include "zoo.h"
#include "fails.h"
#include "vectors.h"

/* A program names the modules it lets its embedded runtimes use.  */
static const struct { const char *name; const sim_module *module; } known[] = {
  { "zoo", &zoo__module },
  { "fails", &fails__module },
  { "vectors", &vectors__module },
};

enum op
{
  STOP, ADD_MODULE, FIND_CLASS, FIND_PROC, FIND_METHOD, FIND_ATTR,
  CREATE, CALL_METHOD, CALL_PROC, GET_ATTR, SET_ATTR, FREE_HANDLE
};

struct embedded
{
  pthread_t thread;
  pthread_mutex_t mu;
  pthread_cond_t wake, finished;
  bool ready, has_job, done, failed;
  sim_runtime *rt;
  /* The modules the runtime knows, which it reads through a provider.  */
  const sim_module *modules[sizeof known / sizeof known[0] + 1];
  /* The job.  */
  enum op op;
  long a, b;
  const char *name;
  sim_arglist *args;
  sim_result *result;
  long ret;
  char error[256];
};

static void
execute (struct embedded *e)
{
  sim_runtime *rt = e->rt;
  switch (e->op)
    {
    case STOP:
      break;
    case ADD_MODULE:
      e->ret = 0;
      for (unsigned i = 0; i < sizeof known / sizeof known[0]; i++)
	if (!strcasecmp (known[i].name, e->name))
	  {
	    unsigned n = 0;
	    while (e->modules[n] && e->modules[n] != known[i].module)
	      n++;
	    e->modules[n] = known[i].module;
	    e->ret = 1;
	  }
      break;
    case FIND_CLASS: e->ret = (long) sim_find_class (rt, e->name); break;
    case FIND_PROC: e->ret = (long) sim_find_proc (rt, e->name); break;
    case FIND_METHOD: e->ret = (long) sim_find_method (rt, (const sim_xclass *) e->a, e->name, (unsigned) e->b); break;
    case FIND_ATTR: e->ret = (long) sim_find_attr (rt, (const sim_xclass *) e->a, e->name, (unsigned) e->b); break;
    case CREATE: e->ret = (long) sim_create_instance_with (rt, (const sim_xclass *) e->a, e->args); break;
    case CALL_METHOD: sim_call_method_with (rt, (sim_handle) e->a, (const sim_xproc *) e->b, e->args, e->result); break;
    case CALL_PROC: sim_call_proc_with (rt, (const sim_xproc *) e->a, e->args, e->result); break;
    case GET_ATTR: sim_get_attr_with (rt, (sim_handle) e->a, (const sim_xattr *) e->b, e->result); break;
    case SET_ATTR: sim_set_attr_with (rt, (sim_handle) e->a, (const sim_xattr *) e->b, e->args); break;
    case FREE_HANDLE: sim_handle_free ((sim_handle) e->a); break;
    }
}

/* Runs when the thread ends in an error, to wake the caller waiting for it.  */
static void
died (void *arg)
{
  struct embedded *e = arg;
  const char *error = e->rt ? sim_runtime_error (e->rt) : NULL;
  pthread_mutex_lock (&e->mu);
  e->failed = true;
  snprintf (e->error, sizeof e->error, "%s", error ? error : "failed to start");
  e->has_job = false;
  e->done = e->ready = true;
  pthread_cond_broadcast (&e->finished);
  pthread_mutex_unlock (&e->mu);
}

static void *
worker (void *arg)
{
  struct embedded *e = arg;
  pthread_cleanup_push (died, e);
  e->rt = sim_start_with (0, NULL, sim_modules_array (e->modules));
  pthread_mutex_lock (&e->mu);
  e->ready = true;
  pthread_cond_broadcast (&e->finished);
  for (;;)
    {
      while (!e->has_job)
	pthread_cond_wait (&e->wake, &e->mu);
      pthread_mutex_unlock (&e->mu);
      execute (e);
      pthread_mutex_lock (&e->mu);
      e->has_job = false;
      e->done = true;
      pthread_cond_broadcast (&e->finished);
      if (e->op == STOP)
	{
	  break;
	}
    }
  pthread_mutex_unlock (&e->mu);
  sim_stop ();
  pthread_cleanup_pop (0);
  return NULL;
}

/* Hands the job to the thread and waits; 0 once the runtime has failed.  */
static long
run (long h, enum op op, long a, long b, const char *name, long args, long result)
{
  struct embedded *e = (struct embedded *) h;
  long ret = 0;
  pthread_mutex_lock (&e->mu);
  if (!e->failed)
    {
      e->op = op; e->a = a; e->b = b; e->name = name;
      e->args = (sim_arglist *) args;
      e->result = (sim_result *) result;
      e->ret = 0;
      e->done = false;
      e->has_job = true;
      pthread_cond_signal (&e->wake);
      while (!e->done)
	pthread_cond_wait (&e->finished, &e->mu);
      ret = e->ret;
    }
  pthread_mutex_unlock (&e->mu);
  return e->failed ? 0 : ret;
}

long
emb_start (void)
{
  struct embedded *e = calloc (1, sizeof *e);
  pthread_mutex_init (&e->mu, NULL);
  pthread_cond_init (&e->wake, NULL);
  pthread_cond_init (&e->finished, NULL);
  pthread_create (&e->thread, NULL, worker, e);
  pthread_mutex_lock (&e->mu);
  while (!e->ready)
    pthread_cond_wait (&e->finished, &e->mu);
  pthread_mutex_unlock (&e->mu);
  return (long) e;
}

/* The message of the error that ended the runtime, without its position; "" if it is running.  */
char *
emb_error (long h)
{
  struct embedded *e = (struct embedded *) h;
  char *at;
  if (!e->failed)
    return "";
  at = strstr (e->error, ": run-time error: ");
  return at ? at + 2 : e->error;
}

void
emb_stop (long h)
{
  struct embedded *e = (struct embedded *) h;
  run (h, STOP, 0, 0, NULL, 0, 0);
  pthread_join (e->thread, NULL);
  if (e->failed)
    {
      sim_runtime_free (e->rt);
    }
  free (e);
}

long emb_add_module (long h, char *name) { return run (h, ADD_MODULE, 0, 0, name, 0, 0); }
long emb_find_class (long h, char *name) { return run (h, FIND_CLASS, 0, 0, name, 0, 0); }
long emb_find_proc (long h, char *name) { return run (h, FIND_PROC, 0, 0, name, 0, 0); }
long emb_find_method (long h, long c, char *name, long allow) { return run (h, FIND_METHOD, c, allow, name, 0, 0); }
long emb_find_attr (long h, long c, char *name, long allow) { return run (h, FIND_ATTR, c, allow, name, 0, 0); }
long emb_create (long h, long c, long args) { return run (h, CREATE, c, 0, NULL, args, 0); }
void emb_call_method (long h, long o, long m, long args, long res) { run (h, CALL_METHOD, o, m, NULL, args, res); }
void emb_call_proc (long h, long p, long args, long res) { run (h, CALL_PROC, p, 0, NULL, args, res); }
void emb_get_attr (long h, long o, long a, long res) { run (h, GET_ATTR, o, a, NULL, 0, res); }
void emb_set_attr (long h, long o, long a, long args) { run (h, SET_ATTR, o, a, NULL, args, 0); }
void emb_free_handle (long h, long o) { run (h, FREE_HANDLE, o, 0, NULL, 0, 0); }

/* Argument lists and results need no runtime, and no thread hand-over.  */
long emb_args_new (void) { return (long) sim_arglist_new (); }
void emb_args_clear (long a) { sim_arglist_clear ((sim_arglist *) a); }
void emb_args_free (long a) { sim_arglist_free ((sim_arglist *) a); }
void emb_args_int (long a, long v) { sim_arglist_int ((sim_arglist *) a, v); }
void emb_args_real (long a, double v) { sim_arglist_real ((sim_arglist *) a, v); }
void emb_args_bool (long a, char v) { sim_arglist_bool ((sim_arglist *) a, v); }
void emb_args_char (long a, char v) { sim_arglist_char ((sim_arglist *) a, (sim_char) v); }
void emb_args_text (long a, char *v) { sim_arglist_text ((sim_arglist *) a, v); }
void emb_args_ref (long a, long h) { sim_arglist_ref ((sim_arglist *) a, (sim_handle) h); }
long emb_result_new (void) { return (long) sim_result_new (); }
void emb_result_free (long r) { sim_result_free ((sim_result *) r); }
long emb_result_kind (long r) { return (long) sim_result_kind ((sim_result *) r); }
long emb_result_int (long r) { return (long) sim_result_int ((sim_result *) r); }
double emb_result_real (long r) { return sim_result_real ((sim_result *) r); }
char emb_result_bool (long r) { return sim_result_bool ((sim_result *) r); }
char emb_result_char (long r) { return (char) sim_result_char ((sim_result *) r); }
char *emb_result_text (long r) { const char *t = sim_result_text ((sim_result *) r); return (char *) (t ? t : ""); }
long emb_result_ref (long r) { return (long) sim_result_ref ((sim_result *) r); }

/* An array of Simula's comes as the address of its first element; the
   call reads it and, for a parameter by reference, writes it back.  */
void emb_args_int_array (long a, long lo, long hi, long *x) { sim_arglist_array1 ((sim_arglist *) a, SIM_X_INT, lo, hi, x); }
void emb_args_real_array (long a, long lo, long hi, double *x) { sim_arglist_array1 ((sim_arglist *) a, SIM_X_REAL, lo, hi, x); }
long emb_result_array_count (long r) { return (long) sim_result_array_count ((sim_result *) r); }
long emb_result_array_int (long r, long pos) { return (long) sim_result_array_int ((sim_result *) r, pos); }
double emb_result_array_real (long r, long pos) { return sim_result_array_real ((sim_result *) r, pos); }
