-- SOAP bindings from local WSDL files. A component selects KD SOAP by
-- including <wsdl_NAME.h>, and gSOAP by including one of its headers. [[soap]]
-- in easypp.conf can name another file or header.

local function is_header(name) return name:match("^[%w_.-]+%.h$") ~= nil end
local function is_map(name) return name:match("^[%w_.-]+%.nsmap$") ~= nil end
local function is_proxy(name) return is_header(name) and name:match("^soap.*Proxy%.h$") ~= nil end
local function is_gsoap(name) return name == "soapH.h" or name == "soapStub.h" or is_proxy(name) end

-- Every schema that `wsdl` includes, directly or not.
local function schemas_of(wsdl)
  local locations = { "location", "schemaLocation" }
  local tags = { import = locations, include = locations, redefine = locations, override = locations }
  local pending, seen = { { "", wsdl } }, {}
  while #pending > 0 do
    local file, path, reason = project_file(table.unpack(table.remove(pending)))
    if not file then
      error("cannot resolve SOAP schema " .. path .. ": " .. reason, 0)
    elseif not file.real then
      error("SOAP schema " .. path .. " is outside the project", 0)
    end
    if not seen[file.real] then
      seen[file.real] = true
      local elements, problem, readable = xml(path, tags)
      if not elements and readable then
        error(path .. ": malformed SOAP schema: " .. problem, 0)
      elseif not elements then
        error("cannot read SOAP schema " .. path .. ": " .. problem, 0)
      end
      for _, element in ipairs(elements) do
        local name = element.value
        if name:find(":", 1, true) or name:sub(1, 1) == "/" then
          error(path .. ': use a local relative path for SOAP import "' .. name .. '"', 0)
        elseif name ~= "" then
          table.insert(pending, { file.folder, name })
        end
      end
    end
  end
  seen[wsdl] = nil
  return sorted(seen)
end

local function gsoap(component, header)
  local c, cpp = false, false
  for _, file in ipairs(component.files()) do
    c = c or file.language == "c"
    cpp = cpp or file.language == "c++"
  end
  local proxies, maps = {}, {}
  for name in pairs(component.includes) do
    if is_proxy(name) then proxies[name] = true end
    if is_map(name) then maps[name] = true end
  end
  if header and is_proxy(header) then proxies[header] = true end
  if c and not cpp and next(proxies) then
    error("gSOAP Proxy.h needs C++; include soapH.h for the C client API", 0)
  end
  local binding = {
    gsoap = true,
    c = c and not cpp,
    proxies = sorted(proxies),
    maps = sorted(maps),
    alias = header and not is_gsoap(header) and header or nil,
    headers = { "soapH.h", "soapStub.h" },
  }
  table.move(binding.proxies, 1, #binding.proxies, #binding.headers + 1, binding.headers)
  table.move(binding.maps, 1, #binding.maps, #binding.headers + 1, binding.headers)
  table.insert(binding.headers, binding.alias)
  return binding
end

-- The binding for each WSDL that the component uses.
local function choose(files, component)
  local hint = component.folder .. ": set wsdl, backend and header in [[soap]] in easypp.conf"
  local selected, has_gsoap = {}, false
  for _, setting in ipairs(component.settings) do
    local path = setting.path
    if selected[path] then
      error(component.folder .. ": SOAP WSDL " .. path .. " is configured twice", 0)
    elseif setting.backend == "gsoap" then
      selected[path] = gsoap(component, setting.header)
      has_gsoap = true
    else
      selected[path] = { headers = { setting.header or "wsdl_" .. setting.stem .. ".h" } }
    end
  end
  local configured = {}
  for _, binding in pairs(selected) do
    if not binding.gsoap then configured[binding.headers[1]] = true end
  end

  local stems = by_stem(files)
  for _, header in ipairs(sorted(component.includes)) do
    local found = is_header(header) and stems[header:match("^wsdl_(.*)%.h$")]
    if found and not configured[header] then
      if #found > 1 then error("multiple WSDLs match " .. header .. ". " .. hint, 0) end
      local path = found[1].path
      if selected[path] then
        error(header .. " conflicts with the configured output for " .. path, 0)
      end
      selected[path] = { headers = { header } }
    end
  end

  local wants_gsoap = false
  for header in pairs(component.includes) do wants_gsoap = wants_gsoap or is_gsoap(header) end
  if wants_gsoap and not has_gsoap then
    local free = {}
    for _, file in ipairs(files) do
      if not selected[file.path] then table.insert(free, file.path) end
    end
    if #free ~= 1 then error("cannot choose a WSDL for the gSOAP headers. " .. hint, 0) end
    selected[free[1]] = gsoap(component)
  end

  if not next(selected) then
    for stem in pairs(stems) do
      if component.includes[stem .. ".h"] then error("ambiguous SOAP header. " .. hint, 0) end
    end
  end
  local clients = 0
  for _, binding in pairs(selected) do clients = clients + (binding.gsoap and 1 or 0) end
  if clients > 1 then
    error(component.folder .. ": gSOAP client bindings share generated symbols."
      .. " Select one WSDL per component", 0)
  end
  return selected
end

local function kdsoap_command(wsdl, header, component)
  local server = false
  for name in pairs(component.includes) do
    server = server or name:match("^KDSoapServer/") or name:match("^KDSoapServerObjectInterface")
  end
  local base = header:sub(1, -3)
  return {
    name = "kdwsdl2cpp",
    input = wsdl,
    outputs = { base .. ".cpp", header },
    command = {
      "kdwsdl2cpp", "--use-local-files-only", server and { "--server" } or {},
      "--both", "{output_dir}/" .. base, "{input}",
    },
    packages = {
      server and "KDSoap::kdsoap-server" or "KDSoap::kdsoap",
      server and "KDSoap::kdsoap" or "Qt6Core",
      server and "Qt6Core" or nil,
    },
  }, moc("moc_" .. base .. ".cpp", { input = wsdl, from = header })
end

local function gsoap_commands(wsdl, binding)
  local extension = binding.c and ".c" or ".cpp"
  local c = binding.c and { "-c" } or {}
  local outputs = { "soapC" .. extension, "soapH.h", "soapStub.h" }
  for _, proxy in ipairs(binding.proxies) do
    table.insert(outputs, proxy:sub(1, -3) .. ".cpp")
    table.insert(outputs, proxy)
  end
  local has_proxies = #binding.proxies > 0
  if not has_proxies then table.insert(outputs, "soapClient" .. extension) end
  table.move(binding.maps, 1, #binding.maps, #outputs + 1, outputs)
  return {
    name = "wsdl2h",
    title = "wsdl2h / soapcpp2",
    install = "the gSOAP development tools",
    input = wsdl,
    public = false,
    outputs = "wsdl-interface.h",
    share = { typemap = "gsoap/WS/typemap.dat" },
    command = { "wsdl2h", c, { "-t", "{typemap}" }, "-o", "{output1}", "{input}" },
  }, {
    name = "soapcpp2",
    install = "the gSOAP development tools",
    input = wsdl,
    from = "wsdl-interface.h",
    outputs = outputs,
    share = { imports = "gsoap/import/" },
    command = {
      "soapcpp2", "-C", "-L", "-x", "-d", "{output_dir}", c, { "-I", "{imports}" },
      has_proxies and { "-j" } or {}, "{input}",
    },
    packages = binding.c and "gsoap" or "gsoap++",
    provides = { "stdsoap2.h", "gsoap/stdsoap2.h" },
    writes = binding.alias and { [binding.alias] = '#pragma once\n#include "soapH.h"\n' },
  }
end

generator {
  files = "*.wsdl",
  settings = "soap",
  together = true,
  directory = "soap",
  public = true,
  resolve = true,
  exact = "cmake",
  describe = function(files, component)
    local selected = choose(files, component)
    local existing, generated, commands = {}, {}, {}
    for _, file in ipairs(next(selected) and component.files() or {}) do existing[file.name] = true end
    for _, wsdl in ipairs(sorted(selected)) do
      local binding = selected[wsdl]
      for _, header in ipairs(binding.headers) do
        if not is_header(header) and not is_map(header) then
          error(wsdl .. ': invalid SOAP output filename "' .. header .. '"', 0)
        elseif generated[header] then
          error(component.folder .. ": multiple SOAP bindings generate " .. header, 0)
        elseif existing[header] then
          error(wsdl .. ": " .. header .. " already exists in the component", 0)
        end
        generated[header] = true
      end
      local schemas = schemas_of(wsdl)
      if binding.gsoap then
        local interface, sources = gsoap_commands(wsdl, binding)
        interface.imports = schemas
        table.insert(commands, interface)
        table.insert(commands, sources)
      else
        local bindings, metadata = kdsoap_command(wsdl, binding.headers[1], component)
        bindings.imports = schemas
        table.insert(commands, bindings)
        table.insert(commands, metadata)
      end
    end
    return commands
  end,
}
