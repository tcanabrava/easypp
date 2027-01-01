-- Qt D-Bus bindings, for each <dbus/NAME_proxy.h> or <dbus/NAME_adaptor.h> that
-- a component includes. The introspection XML is in the component's dbus folder.

-- The class that an adaptor belongs to, and its header.
local function parent_of(xml, component)
  local class = xml.folder:sub(#component.folder + 1):match("^/dbus/([%a_][%w_]*)$")
  if not class then error(xml.path .. ": put adaptor XML under dbus/<ParentClass>/", 0) end
  local headers = {}
  for _, file in ipairs(component.files()) do
    if file.header and file.folder == component.folder and file.stem:lower() == class:lower() then
      table.insert(headers, file.path)
    end
  end
  if #headers ~= 1 then
    error(xml.path .. ": expected one header for D-Bus adaptor parent " .. class
      .. " next to the dbus directory", 0)
  end
  return class, headers[1]
end

-- The header with declarations that all bindings of the component need.
local function types_of(component)
  for _, file in ipairs(component.files()) do
    if file.name == "types.h" and file.folder == component.folder .. "/dbus" then return file.path end
  end
  return nil
end

local function generate(xml, output, component)
  local base = "dbus/" .. plain(output)
  local command = { "qdbusxml2cpp", "-m" }
  local function add(...)
    for _, word in ipairs({ ... }) do table.insert(command, word) end
  end
  local adaptor = output:match("_adaptor$")
  local imports = {}
  table.insert(imports, types_of(component))
  if adaptor then
    local class, header = parent_of(xml, component)
    table.insert(imports, header)
    add("-a", "{output_dir}/" .. base, "-l", class)
  else
    add("-p", "{output_dir}/" .. base)
  end
  for i in ipairs(imports) do add("-i", "{include" .. i .. "}") end
  add("{input}")
  return {
    input = xml.path,
    title = adaptor and "adaptor" or "proxy",
    imports = imports,
    outputs = { base .. ".cpp", base .. ".h" },
    command = command,
  }, moc("dbus/moc_" .. plain(output) .. ".cpp", {
    input = xml.path,
    title = adaptor and "adaptor" or "proxy",
    from = base .. ".h",
    included = true,
  })
end

generator {
  name = "qdbusxml2cpp",
  files = "*.xml",
  includes = { "dbus/*_proxy.h", "dbus/*_adaptor.h" },
  together = true,
  packages = "Qt6DBus",
  qt = true,
  counted = { "qdbusxml2cpp", "outputs" },
  cmake_directory = "qt-dbus",
  from_project = true,
  describe = function(files, component)
    local owned = {}
    for _, file in ipairs(files) do
      local root = component.folder .. "/dbus"
      if file.folder == root or file.folder:match("^(.*)/[^/]+$") == root then
        table.insert(owned, file)
      end
    end
    local schemas = by_stem(owned)
    local commands = {}
    for _, header in ipairs(sorted(component.includes)) do
      local output = header:match("^dbus/(.*)%.h$")
      local stem = output and (output:match("^(.*)_adaptor$") or output:match("^(.*)_proxy$"))
      local found = stem and schemas[stem]
      if found and #found > 1 then
        local paths = {}
        for i, file in ipairs(found) do paths[i] = file.path end
        error("multiple D-Bus XML files match " .. header .. ": " .. table.concat(paths, ", "), 0)
      elseif found then
        local bindings, metadata = generate(found[1], output, component)
        table.insert(commands, bindings)
        table.insert(commands, metadata)
      end
    end
    return commands
  end,
}
