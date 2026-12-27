"Lamp: a small game to test the round trip."
<VERSION ZIP>
<CONSTANT RELEASEID 7>
<DIRECTIONS NORTH SOUTH>
<GLOBAL HERE <>>
<GLOBAL SCORE 0>
<GLOBAL MOVES 0>
<GLOBAL SEED 7>
<GLOBAL INBUF <ITABLE BYTE 80>>
<GLOBAL LEXBUF <ITABLE BYTE 80>>
<GLOBAL COUNTS <TABLE 3 1 4 1 5 9 2 6>>
<GLOBAL NOISES <LTABLE "A mouse squeaks." "The wind howls." "Something drips.">>
<OBJECT ROOMS (DESC "nowhere")>
<OBJECT CELLAR (IN ROOMS) (DESC "Cellar") (SYNONYM CELLAR) (SIZE 3)>
<OBJECT ATTIC (IN ROOMS) (DESC "Attic") (SYNONYM ATTIC) (SIZE 9) (FLAGS LIGHTED)>
<OBJECT PLAYER (IN CELLAR) (DESC "you")>
<OBJECT LAMP (IN CELLAR) (DESC "brass lamp") (SYNONYM LAMP LIGHT) (SIZE 20) (FLAGS TAKEN)>
<OBJECT COIN (IN ATTIC) (DESC "gold coin") (SYNONYM COIN) (SIZE 200)>
<BUZZ TAKE DROP LOOK GO QUIT COUNT WAIT ON>

<ROUTINE GO ()
  <SETG HERE ,CELLAR>
  <PUTB ,INBUF 0 78>
  <PUTB ,LEXBUF 0 10>
  <TELL "LAMP: a test of our own." CR>
  <LOOKING>
  <MAIN>>

<ROUTINE MAIN ("AUX" W N)
  <REPEAT ()
    <TELL CR ">">
    <READ ,INBUF ,LEXBUF>
    <SETG MOVES <+ ,MOVES 1>>
    <SET W <GET ,LEXBUF 1>>
    <SET N <GET ,LEXBUF 3>>
    <COND (<EQUAL? .W ,W?QUIT> <TELL "Score " N ,SCORE " in " N ,MOVES "." CR> <QUIT>)
          (<EQUAL? .W ,W?LOOK> <LOOKING>)
          (<EQUAL? .W ,W?GO ,W?NORTH ,W?SOUTH> <WALK>)
          (<EQUAL? .W ,W?TAKE> <TAKING <FIND-IT .N>>)
          (<EQUAL? .W ,W?DROP> <DROPPING <FIND-IT .N>>)
          (<EQUAL? .W ,W?LIGHT ,W?ON> <LIGHTING>)
          (<EQUAL? .W ,W?COUNT> <TELL "The sum is " N <SUM ,COUNTS 8> "." CR>)
          (<EQUAL? .W ,W?WAIT> <NOISE>)
          (T <TELL "I don't know how to do that." CR>)>>>

<ROUTINE FIND-IT (W "AUX" (O 0))
  <REPEAT ()
    <SET O <+ .O 1>>
    <COND (<G? .O 6> <RFALSE>)
          (<NAMED? .O .W> <RETURN .O>)>>>

<ROUTINE NAMED? (O W "AUX" P L)
  <SET P <GETPT .O ,P?SYNONYM>>
  <COND (<NOT .P> <RFALSE>)>
  <SET L </ <PTSIZE .P> 2>>
  <REPEAT ()
    <COND (<L? <SET L <- .L 1>> 0> <RFALSE>)
          (<EQUAL? <GET .P .L> .W> <RTRUE>)>>>

<ROUTINE LOOKING ("AUX" O)
  <COND (<NOT <OR <FSET? ,HERE ,LIGHTED> <FSET? ,LAMP ,LIGHTED>>>
         <TELL "It is dark. You feel a lamp." CR>
         <RTRUE>)>
  <TELL "You are in the " D ,HERE "." CR>
  <SET O <FIRST? ,HERE>>
  <REPEAT ()
    <COND (<NOT .O> <RETURN>)
          (<NOT <EQUAL? .O ,PLAYER>> <TELL "There is a " D .O " here." CR>)>
    <SET O <NEXT? .O>>>
  <RTRUE>>

<ROUTINE WALK ()
  <SETG HERE <COND (<EQUAL? ,HERE ,CELLAR> ,ATTIC) (T ,CELLAR)>>
  <MOVE ,PLAYER ,HERE>
  <LOOKING>>

<ROUTINE TAKING (O)
  <COND (<NOT .O> <TELL "Take what?" CR> <RFALSE>)
        (<IN? .O ,PLAYER> <TELL "You have it." CR> <RFALSE>)
        (<NOT <IN? .O ,HERE>> <TELL "It is not here." CR> <RFALSE>)>
  <MOVE .O ,PLAYER>
  <SETG SCORE <+ ,SCORE <GETP .O ,P?SIZE>>>
  <TELL "Taken: " D .O "." CR>>

<ROUTINE DROPPING (O)
  <COND (<AND .O <IN? .O ,PLAYER>>
         <MOVE .O ,HERE>
         <SETG SCORE <- ,SCORE <GETP .O ,P?SIZE>>>
         <TELL "Dropped." CR>)
        (T <TELL "You don't have that." CR>)>>

<ROUTINE LIGHTING ()
  <COND (<FSET? ,LAMP ,LIGHTED> <FCLEAR ,LAMP ,LIGHTED> <TELL "The lamp is off." CR>)
        (T <FSET ,LAMP ,LIGHTED> <TELL "The lamp is on." CR> <LOOKING>)>>

<ROUTINE SUM (TBL N "AUX" (S 0))
  <REPEAT ()
    <COND (<L? <SET N <- .N 1>> 0> <RETURN .S>)>
    <SET S <+ .S <GET .TBL .N>>>>>

<ROUTINE NOISE ()
  <SETG SEED <MOD <+ <* ,SEED 5> 3> 97>>
  <TELL <GET ,NOISES <+ <MOD ,SEED 3> 1>> CR>>
