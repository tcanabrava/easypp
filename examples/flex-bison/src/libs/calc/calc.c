#include "calc.h"
#include "parser.tab.h"

struct yy_buffer_state;
struct yy_buffer_state *yy_scan_string(const char *text);
void yy_delete_buffer(struct yy_buffer_state *buffer);
extern int calc_result;

int evaluate(const char *expression)
{
    struct yy_buffer_state *buffer = yy_scan_string(expression);
    int status = yyparse();
    yy_delete_buffer(buffer);
    return status == 0 ? calc_result : -1;
}
