/* A panic ends the program, so nothing ever reads the tables that lead back
   from one function to the other. */
SECTIONS { /DISCARD/ : { *(.eh_frame) *(.gcc_except_table .gcc_except_table.*) } } INSERT AFTER .text;
