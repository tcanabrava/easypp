-- Translations in po/<locale>/<domain>.po.

generator {
  name = "msgfmt",
  title = "gettext catalogs",
  install = "the gettext tools",
  folders = "po/**",
  files = "*.po",
  command = { "msgfmt", "-o", "{output1}", "--", "{input}" },
  describe = function(file)
    local locale = (file.folder or ""):match("^po/([^/]+)$")
    if not locale then error("should be in po/<locale>/<domain>.po", 0) end
    return { outputs = "locale/" .. plain(locale) .. "/LC_MESSAGES/{stem}.mo" }
  end,
}
