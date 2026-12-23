"""CHAT-20: fixed row projections (# = ink) so font changes can't hide a regression."""
from fade import count_lines

# Single and wrapped profiles. In the dotted examples (DejaVu Sans 17 px), dots clear bodies by two rows.
for title, single, wrapped in [
    ("minimise invoices", "##--##########", "##--##########--------##--##########"),
    ("jazz music", "##--##############", "##--##############----##--##########"),
    ("moss roses", "##########", "##########------##########"),
    ("short final band", "##############", "##############------###"),
    ("short first band", "##############", "###------##############"),
]:
    for profile, expected in [(single, 1), (wrapped, 2)]:
        seen = count_lines(row == "#" for row in profile)
        if seen != expected:
            raise SystemExit(f"CHAT-20: {title!r} {profile}: expected {expected} lines, saw {seen}")
