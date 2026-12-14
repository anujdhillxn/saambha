# Cost

Saambha sits on the desktop all day, so left alone it must cost next to nothing. Measured on the
release build at its quietest over a few 5-second windows, with its processes' memory as PSS.

- **COST-1** Left alone, with the chat closed: under 1% of a core, 20 wakeups a second and 30 MB.
- **COST-2** Left alone with the chat open on a conversation of 30 exchanges, each with every kind of
  component: under 2% of a core, 40 wakeups a second and 60 MB.
- **COST-3** While working, with the chat closed: under 5% of a core, 80 wakeups a second and 35 MB.
- **COST-4** While several conversations are working at once, with the chat open: under 5% of a core, 80 wakeups a second and 60 MB.
