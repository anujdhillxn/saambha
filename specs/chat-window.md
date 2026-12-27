# The chat in a window

The chat can leave its card by the dot for an ordinary window, and come back.

- **WIN-1** The chat's header has a *Pop out* button just left of the close button. Clicking it moves
  the chat from the card into an ordinary window titled *Saambha*, with the app's icon: its title bar is
  the chat's header bar (sidebar toggle and conversation title on the left; status indicator,
  *Back to the card*, and the window's minimize, maximize and close controls on the right), can be dragged
  to move, resized and maximized, and shows in Alt+Tab and the dock. It opens on the same conversation, at
  the same scroll position, with any text typed but not sent.
- **WIN-2** In the window the same button reads *Back to the card*, the card's close button is hidden, and
  clicking *Back to the card* moves the chat back to the card (shown, as when the dot is clicked). Closing
  the window from its title bar also moves the chat back to the card, which stays hidden. Either way the
  dot comes back, where it was before.
- **WIN-3** While the chat is in the window, the dot is hidden. Anything that would open the card (the wake
  word, `saambha` opening a conversation) raises and focuses the window instead, on that conversation. The
  chat is only ever in one place at a time.
- **WIN-4** The window keeps its size, position and maximized state from one opening to the next. Whether
  the chat is in the window is kept too: Saambha starts with the chat in the window, and the dot hidden
  from the start, when it was left there. Fullscreen isn't kept: a window
  put away or left fullscreen comes back as it was before F11.
- **WIN-5** In a window wider than the card, the conversation stays a readable width (at most about 900
  pixels), centred. The sidebar, the command field, the context bar and everything else work as in the
  card. However small the window is made, the conversation is never narrower than in the card.
- **WIN-6** The window's header shows the status as a coloured dot (for ready, listening, speaking, asking),
  or an amber badge with the number of running tasks (1–9, 9+) while work is running, and voice input and
  spoken replies keep working while the chat is in the window.
- **WIN-7** In the window, F11 makes it fullscreen, and F11 again (or Escape) brings it back to the size it
  was. Escape doesn't leave the window or close the chat. F11 does nothing in the card.
