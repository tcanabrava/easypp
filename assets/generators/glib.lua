-- GLib resources, D-Bus bindings and settings.

local tools = "the GLib development tools"

generator {
  name = "glib-compile-resources",
  title = "GResource",
  install = tools,
  files = "*.gresource.xml",
  packages = "gio-2.0",
  resource = true,
  outputs = "gresource_{index}.c",
  depfile = "gresource_{index}.d",
  depfile_format = "glib",
  command = {
    "glib-compile-resources", "--generate-source",
    "--c-name", "easypp_{component}_gresource_{index}",
    "--sourcedir", "{input_dir}",
    "--target", "{output1}",
    "--dependency-file", "{depfile}",
    "{input}",
  },
}

generator {
  name = "gdbus-codegen",
  install = tools,
  resolve = true,
  files = "*.gdbus.xml",
  packages = "gio-2.0",
  directory = "gdbus",
  public = true,
  outputs = { "{stem}.c", "{stem}.h" },
  -- The generated source also includes its header by this name, so the output
  -- folder is not part of it.
  command = {
    "gdbus-codegen", "--generate-c-code={stem}",
    "--output-directory", "{output_dir}",
    "{input}",
  },
}

-- The compiler reads all schemas of a folder and writes one cache.
generator {
  name = "glib-compile-schemas",
  title = "GSettings schemas",
  install = tools,
  folders = { "data", "data/glib-2.0/schemas" },
  files = { "*.gschema.xml", "*.enums.xml", "*.gschema.override" },
  together = true,
  outputs = "glib-2.0/schemas/gschemas.compiled",
  -- Without --strict, GLib skips a broken file and reports success.
  command = {
    "glib-compile-schemas", "--strict",
    "--targetdir", "{output_dir}/glib-2.0/schemas",
    "{input}",
  },
  describe = function(files)
    local defined = false
    for _, file in ipairs(files) do
      if file.folder ~= files[1].folder then
        error(files[1].folder .. "/" .. files[1].name .. " and " .. file.folder .. "/" .. file.name
          .. " are in different folders. Keep all GSettings schemas in data or in data/glib-2.0/schemas", 0)
      end
      defined = defined or file.name:match("%.gschema%.xml$") ~= nil
    end
    -- Enumerations and overrides alone belong to the schemas of another package.
    return defined and { input = files[1].folder } or nil
  end,
}
