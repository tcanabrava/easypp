%{
#include <stdio.h>
int yylex(void);
void yyerror(const char *message);
int calc_result;
%}
%token NUMBER
%left '+'
%%
input: expression { calc_result = $1; };
expression: NUMBER { $$ = $1; }
          | expression '+' expression { $$ = $1 + $3; };
%%
void yyerror(const char *message)
{
    fprintf(stderr, "%s\n", message);
}
