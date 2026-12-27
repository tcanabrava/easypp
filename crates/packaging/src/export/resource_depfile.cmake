# Keep GLib's escaped rule intact. Decode paths only to find symlinks.
read_depfile(glib-compile-resources)
string(REGEX MATCHALL "([^ \t\r\n\\\\]|\\\\.)+" paths "${prerequisites}")
string(REPLACE "$$" "$" paths "${paths}")
string(REGEX REPLACE "\\\\([ \t#])" "\\1" paths "${paths}")
string(REGEX REPLACE "[\r\n]+$" "" rule "${original_rule}")
write_rule("${depfile}" "${rule}" "${paths}")
