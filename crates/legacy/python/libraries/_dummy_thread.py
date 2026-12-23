"""Python has threads everywhere now."""

from _thread import *  # noqa: F403
from _thread import LockType, allocate_lock, error, exit, get_ident, interrupt_main, stack_size, start_new_thread
