"Words of data that are packed addresses, and some that only look so."
<VERSION ZIP>
<CONSTANT RELEASEID 1>
<GLOBAL HERE <>>
<GLOBAL SCORE 0>
<GLOBAL MOVES 0>
<GLOBAL TALE "a global">
<GLOBAL KEPT <TABLE 0 0 0>>
<GLOBAL MANY <LTABLE "one" "two" "three" "four" "five" "six" "seven" "eight" "nine" "ten" "eleven"
                     "twelve" "thirteen" "fourteen" "fifteen" "sixteen" "seventeen" "eighteen">>
<GLOBAL NUMBERS <TABLE FIRST-ACT SECOND-ACT 3>>
<GLOBAL MIXED <TABLE "read as bytes too" "never read" 5>>
<GLOBAL PAIR <TABLE "beside a number" 30000>>
<PROPDEF NOTE "no note">
<OBJECT ROOMS (DESC "nowhere")>
<OBJECT HALL (IN ROOMS) (DESC "hall") (NOTE "a note") (ACTION FIRST-ACT)>
<OBJECT YARD (IN ROOMS) (DESC "yard") (ACTION SECOND-ACT)>
<OBJECT LOFT (IN ROOMS) (DESC "loft") (NOTE "another note") (ACTION FIRST-ACT)>

<ROUTINE GO ()
  <SETG HERE ,HALL>
  <TELL ,TALE CR>
  <SETG TALE "another global">
  <TELL ,TALE CR>
  <PUT ,KEPT 1 "a kept text">
  <TELL <GET ,KEPT 1> CR>
  <SAY "an argument">
  <COUNTING>
  <VISIT ,HALL>
  <VISIT ,YARD>
  <VISIT ,LOFT>
  <PUTP ,LOFT ,P?NOTE "a new note">
  <VISIT ,LOFT>
  <TELL N <- <GET ,NUMBERS 0> <GET ,NUMBERS 0>> CR>
  <TELL N <GETB ,MIXED 5> CR>
  ; "No interpreter has this number, which the analysis does not know."
  <COND (<EQUAL? <GETB 0 30> 200>
         <TELL N <GETB ,MIXED 0> <GET ,MIXED 0> <GET ,PAIR <MOD <GETB 0 31> 2>> CR>)>
  <QUIT>>

<ROUTINE COUNTING ("AUX" (N 0))
  <REPEAT ()
    <COND (<G? <SET N <+ .N 1>> 18> <RETURN>)>
    <TELL <GET ,MANY .N> " ">>
  <CRLF>>

<ROUTINE SAY (WHAT)
  <TELL .WHAT CR>>

<ROUTINE VISIT (WHERE)
  <TELL <GETP .WHERE ,P?NOTE> ": ">
  <APPLY <GETP .WHERE ,P?ACTION>>>

<ROUTINE FIRST-ACT ()
  <TELL "first" CR>>

<ROUTINE SECOND-ACT ()
  <TELL "second" CR>>
