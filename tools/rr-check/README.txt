rr-check: does ray reconstruction work on this card?

For an AMD Radeon RX 9000 (Windows 11, a current Adrenalin driver). It shows no window and changes
nothing on the computer.

1. Close games and other programs that use the graphics card.
2. Start run-check.cmd and wait. It takes a few minutes; the first run on a card builds shaders.
3. Send back the folder rr-check-result: two reports in plain text and some pictures. The reports
   name the graphics card and its driver, and nothing else about the computer.

What to look for in report.txt: "provider 3" under "FSR RR", numbers there well above those of
"noise, FSR3", and "result: sound" at the end.

The programs in the folder fidelityfx are AMD's, unchanged, under AMD's terms in license.md beside
them. rr-check itself is part of ReScaleFrame, MIT.
