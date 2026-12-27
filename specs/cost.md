# Cost

Saambha sits on the desktop all day, so left alone it must cost next to nothing. Measured on the
release build at its quietest over a few 5-second windows, with its processes' memory as PSS.

- **COST-1** Left alone, with the chat closed: under 1% of a core, 20 wakeups a second and 30 MB.
- **COST-2** Left alone with the chat open on a conversation of 30 exchanges, each with every kind of
  component: under 2% of a core, 40 wakeups a second and 60 MB.
- **COST-3** While working, with the chat closed: under 5% of a core, 80 wakeups a second and 35 MB.
- **COST-4** While several conversations are working at once, with the chat open: under 5% of a core, 80 wakeups a second and 60 MB.
- **COST-5** Left alone with the chat closed after use, within 10 seconds of closing it: under 1% of a core,
  20 wakeups a second and 40 MB, swapped-out memory included. This holds however the chat was closed (the
  card, or the window from its title bar), and however many times it was opened and closed and how many
  conversations of 30 exchanges, each with every kind of component, it showed, scrolled
  all the way through. The memory holds too while a command typed in that chat is still being worked on.
  It holds on a 1920×1080 screen as on a smaller one.
- **COST-6** Left alone with the chat open on a conversation just switched to, not scrolled, within 10 seconds of
  switching: under 2% of a core, 40 wakeups a second and 50 MB, swapped-out memory included. This holds however
  many conversations of 30 exchanges, each with every kind of component, were shown before it, scrolled all
  the way through. The switch itself takes the app's interface under 0.65 seconds of CPU, over the 3 seconds
  after picking the conversation, even when its latest replies are long ones: several paragraphs and lists
  with bold text, code and links.
- **COST-7** However much its harness has kept of the conversation shown (tens of megabytes, after days of
  work), the chat open on it stays within COST-2's CPU and wakeups and 60 MB, swapped-out memory included.
