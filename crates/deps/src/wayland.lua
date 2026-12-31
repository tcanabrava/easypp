-- Qt client bindings for Wayland protocols, for each <qwayland-NAME.h> that a
-- component includes. The protocol's XML is in the component or installed.

local tools = "the Wayland development tools"

local function by_stem(files)
  local stems = {}
  for _, file in ipairs(files) do
    stems[file.stem] = stems[file.stem] or {}
    table.insert(stems[file.stem], file)
  end
  return stems
end

local function sorted(set)
  local list = {}
  for name in pairs(set) do table.insert(list, name) end
  table.sort(list)
  return list
end

-- The name of a protocol, the interfaces it defines, and those it uses.
local function read(file)
  local elements = xml(file.path, "protocol", { protocol = "name", interface = "name", arg = "interface" })
  if not elements then return nil end
  local protocol = { file = file, name = elements[1].value:gsub("_", "-"), defines = {}, uses = {} }
  if not protocol.name:match("^[%w-]+$") then
    error(file.path .. " has an invalid Wayland protocol name", 0)
  end
  for i = 2, #elements do
    local element = elements[i]
    if element.tag == "interface" then
      protocol.defines[element.value] = true
    elseif element.tag == "arg" then
      protocol.uses[element.value] = true
    end
  end
  return protocol
end

local function generate(commands, protocol, bindings)
  local function add(name, output, arguments)
    local command = { name, table.unpack(arguments) }
    table.insert(commands, {
      input = protocol.file.path,
      name = name,
      install = tools,
      outputs = output,
      command = command,
      stdout = name == "qtwaylandscanner",
    })
  end
  local name = protocol.name
  add("wayland-scanner", "wayland-" .. name .. "-client-protocol.h",
    { "--include-core-only", "client-header", "{input}", "{output1}" })
  add("wayland-scanner", "wayland-protocols/wayland-" .. name .. "-protocol.c",
    { "--include-core-only", "private-code", "{input}", "{output1}" })
  if bindings then
    add("qtwaylandscanner", "qwayland-" .. name .. ".h", { "client-header", "{input}", "--header-path=" })
    add("qtwaylandscanner", "qwayland-" .. name .. ".cpp", { "client-code", "{input}", "--header-path=" })
  end
end

generator {
  files = "*.xml",
  includes = "qwayland-*.h",
  together = true,
  packages = { "Qt6Core", "wayland-client" },
  counted = { "qtwaylandscanner", "protocols" },
  cmake_directory = "qt-wayland",
  describe = function(files, component)
    local own = by_stem(files)
    local installed
    local function find_installed()
      installed = installed or by_stem(data_files(
        { "wayland-scanner", "wayland-protocols" },
        { "wayland", "wayland-protocols", "*-wayland-protocols" },
        "*.xml"
      ))
      return installed
    end

    local commands, names, defines, uses = {}, {}, {}, {}
    local function add(protocol, bindings)
      names[protocol.name] = true
      for name in pairs(protocol.defines) do defines[name] = true end
      for name in pairs(protocol.uses) do uses[name] = true end
      generate(commands, protocol, bindings)
    end
    local function missing()
      for _, name in ipairs(sorted(uses)) do
        if not defines[name] then return name end
      end
    end

    for _, header in ipairs(sorted(component.includes)) do
      local name = header:match("^qwayland%-([%w-]+)%.h$")
      local found = name and own[name]
      if name and (found or not component.installed[header]) then
        if found and #found > 1 then
          error("multiple project XML files match <" .. header .. ">", 0)
        end
        found = found or find_installed()[name]
        if not found then
          error("<" .. header .. "> needs " .. name .. ".xml. Add the protocol XML to the component"
            .. " or install it in a Wayland protocol package under XDG_DATA_DIRS.", 0)
        end
        local protocol = read(found[1])
        if not protocol then
          error(found[1].path .. " is missing a Wayland protocol name", 0)
        elseif protocol.name ~= name then
          error(found[1].path .. " declares protocol '" .. protocol.name .. "', expected '" .. name
            .. "' for <" .. header .. ">", 0)
        end
        add(protocol, true)
      end
    end
    if not missing() then return commands end

    -- libwayland-client already has the interfaces of the core protocol.
    local core = find_installed().wayland
    core = core and read(core[1])
    for name in pairs(core and core.defines or {}) do defines[name] = true end
    if not missing() then return commands end

    -- The project's XML comes before that of the system.
    local providers = {}
    local function provide(file)
      local ok, protocol = pcall(read, file)
      for name in pairs(ok and protocol and protocol.defines or {}) do
        providers[name] = providers[name] or protocol
      end
    end
    for _, stem in ipairs(sorted(own)) do
      for _, file in ipairs(own[stem]) do provide(file) end
    end
    for _, stem in ipairs(sorted(installed)) do provide(installed[stem][1]) end
    for name in missing do
      local protocol = providers[name]
      if not protocol then
        error("Wayland interface '" .. name .. "' is referenced but no protocol XML defines it", 0)
      elseif names[protocol.name] then
        error("multiple XML files declare Wayland protocol '" .. protocol.name .. "'", 0)
      end
      add(protocol, false)
    end
    return commands
  end,
}
