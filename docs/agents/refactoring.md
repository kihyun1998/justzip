The refactoring standard: one line per choice, its reason and the issue it
came from. `check-it`'s refactoring reviewer reads it; `ask-it` adds a line
only where the person keeps it.

- The zip builder of the tests and that of the fuzz target are not merged: the fuzz crate would lean on a file of the tests (#3).
