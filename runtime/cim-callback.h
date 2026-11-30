/* cim-callback.h -- calling Simula procedures from C, as with cim.
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory.

   An external C procedure may take a procedure parameter whose
   specification has parameters and a type C can pass: integer, real,
   boolean, character or text, by value or by reference, not by name.  The
   actual parameter can be any such Simula procedure, including a
   procedure attribute of an object:

     external C procedure on_event is
        procedure OnEvent(Handler);
           procedure Handler is procedure Handler(K, S); integer K; text S;;;

   The C function receives a cim_proc.  To call it later, keep a
   cim_callback made from it, which keeps the procedure and what it uses
   alive until freed:

     static cim_callback handler;
     void on_event (cim_proc p) { handler = cim_callback_new (p); }
     ...
     cim_call (handler, "it", 42L, "hello");

   Each argument is described by one character in the format string, and
   must match the Simula procedure's parameter list:

     i  integer        long
     r  real           double
     b  boolean        int
     c  character      int
     t  text           const char *  (copied into a new Simula text;
                                      NULL gives notext)

   A callback must return normally: control leaving it by goto, detach or
   resume is not supported.  Calls are not thread safe and must not be made
   from signal handlers.  */

#ifndef CIM_CALLBACK_H
#define CIM_CALLBACK_H

/* A Simula procedure as C receives it; to be made a cim_callback.  */
typedef struct
{
  void *pp;
  void *psl;
} cim_proc;

typedef struct cim_callback_s *cim_callback;

cim_callback cim_callback_new (cim_proc proc);
void cim_callback_free (cim_callback cb);

void cim_call (cim_callback cb, const char *fmt, ...);
long cim_call_int (cim_callback cb, const char *fmt, ...);
double cim_call_real (cim_callback cb, const char *fmt, ...);
int cim_call_bool (cim_callback cb, const char *fmt, ...);
int cim_call_char (cim_callback cb, const char *fmt, ...);

/* The result is malloc'ed and owned by the caller; NULL for notext.  */
char *cim_call_text (cim_callback cb, const char *fmt, ...);

#endif
