# Pairing

How a device other than this machine gets to use the API (specs/api.yaml).

- **PAIR-1** A device that hasn't paired, or whose token isn't valid, gets 401 on every path but
  `/discover` and `/pair`, and nothing it sends is run.
- **PAIR-2** `POST /pair` asks on the desktop: the chat panel opens showing "<name> (<address>) wants
  to connect", with **Allow** and **Deny**. It does so as soon as Saambha answers requests, even if
  it has only just started. **Allow** answers 200 with a token that works from then on.
- **PAIR-3** **Deny** answers 403, and a later request from the same address gets 403 straight away,
  without asking again.
- **PAIR-4** Removing a device from the devices file (SAAMBHA_DEVICES_FILE, `src/desktop/devices.json` by
  default) unpairs it: its token stops working, and other devices' tokens keep working.
- **PAIR-5** While one device is waiting for an answer, another asking gets 429.
- **PAIR-6** Nobody answering within SAAMBHA_APPROVAL_TIMEOUT seconds (a minute by default) counts as
  **Deny**.
- **PAIR-7** If the waiting device disconnects before anyone answers, its prompt closes, it does not
  count as **Deny**, and a later `POST /pair` from that or another device is asked as usual.
- **PAIR-8** A paired device's token works on every request while other devices pair, and every
  device paired with **Allow** stays paired, however close together they pair. The devices file is
  only readable by its owner. If the devices file exists but can't be read as devices, no token
  works and pairing is refused with an error rather than replacing the file.
