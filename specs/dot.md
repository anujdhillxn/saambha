# The dot

What the dot shows of what Saambha is doing.

- **DOT-1** While any conversation has a run going on or a watched command is running, the dot shows
  Saambha at work, never ready: its badge, which counts those runs and watches, and its look agree.
  This holds for the whole of every kind of run: a command, a scheduled task's run
  (`saambha task <name> ...`), an agent's task up to and including handing its changes back to the
  conversation that asked for it, and a watched command (`saambha watch <command>`).
- **DOT-2** What the dot shows is told to a screen reader too: the dot's accessible description is the
  status line its tooltip shows, exactly "Ready" when nothing is going on, and otherwise what Saambha is
  doing; and while its badge shows, the description ends with " · <n> running", the number the badge shows
  (e.g. "Thinking · 2 running").
- **DOT-3** While working (and not stopping), the dot shows three working-coloured dots along the bottom rim
  of the disc that appear one after another (`•`, `• •`, `• • •`), stepping every ~350 ms, leaving the
  mascot in the centre and the running-count badge at the top right clear.
- **DOT-4** The card opens and closes at once: it's first drawn at its full size, in its place and fully
  opaque, and closing it takes it off the screen whole, with no growing, shrinking or fading either way.
- **DOT-5** However long the card was closed, it reopens on the same section and conversation, at its latest
  message, with any text typed and files attached but not sent. Messages that came meanwhile are there.
- **DOT-6** When the screen changes size, the dot goes where it belongs on the new one, wholly on the screen,
  whether the chat is open or closed. The next click on the dot opens the card, in its place for the
  screen's size then, and it stays open.
