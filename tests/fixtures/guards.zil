<VERSION 3>
<GLOBAL LEVEL 3>
<GLOBAL SAVED 0>
<OBJECT LEVER (DESC "lever") (FLAGS RAISED)>

<ROUTINE GO ()
  <CHECK 0>
  <CHECK 1>
  <TELL N ,SAVED "/" N ,LEVEL CR>
  <QUIT>>

<ROUTINE CHECK (SIDE "AUX" OLD)
  <COND (<ZERO? .SIDE> <PUSH 2> <PUSH 9>)
        (T <PUSH 8> <PUSH 4>)>
  <COND (<G? <POP> <POP>>
         <COND (<FSET? ,LEVER ,RAISED>
                <FCLEAR ,LEVER ,RAISED>
                <SET OLD ,LEVEL>
                <ADJUST>
                <COND (<G? .OLD 1> <SETG SAVED .OLD>)>)>)>
  <RTRUE>>

<ROUTINE ADJUST ()
  <COND (<ZERO? ,LEVEL> <SETG LEVEL 4>)
        (T <SETG LEVEL 0>)>>
