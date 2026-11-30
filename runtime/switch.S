/* switch.S -- coroutine stack switching: selects the implementation for
   the target.  Each provides sim_ctx_switch and sim_ctx_init as specified
   in docs/porting.md.
   Copyright (C) 2026 Torstein Tauno Svendsen
   SPDX-License-Identifier: GPL-2.0-or-later WITH GCC-exception-2.0
   See EXCEPTION in this directory.  */

#if defined(__APPLE__)
#  define SYM(n) _##n
#  define FUNC(n) .globl SYM(n); .private_extern SYM(n); .p2align 4; SYM(n):
#  define END(n)
#else
#  define SYM(n) n
#  define FUNC(n) .globl n; .hidden n; .type n, %function; .p2align 4; n:
#  define END(n) .size n, . - n
#endif

#if defined(__x86_64__) && !defined(_WIN32)
#  include "switch-x86_64.S"
#elif defined(__aarch64__) && !defined(_WIN32)
#  include "switch-aarch64.S"
#else
#  error "no coroutine stack switching for this target; see docs/porting.md"
#endif

/* The stacks are not executable, and the code above is not marked as
   compatible with shadow stacks or branch target checks, which stack
   switching would break.  */
#if defined(__ELF__)
	.section .note.GNU-stack, "", %progbits
#endif
