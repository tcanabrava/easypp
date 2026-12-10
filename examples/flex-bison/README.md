# Flex and Bison calculator

Install Flex, Bison, and a C compiler, then run these commands from this
directory.

```sh
easypp run
easypp test
```

The `calc` library contains a Flex scanner and a Bison parser. Easypp
generates C sources for both and makes the generated `parser.tab.h`
available to the scanner and calculator. The executable evaluates
`20 + 22`; the tests exercise the same library.
