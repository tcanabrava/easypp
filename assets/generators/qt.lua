-- Qt's own generators: moc, uic, rcc and the registration of QML types. CMake
-- builds run them through Qt's CMake functions instead.

-- An unused name: stem.cpp, or stem_2.cpp when two inputs share a stem.
local function unique(names, stem, extension)
  local name, n = stem .. extension, 2
  while names[name] do
    name, n = stem .. "_" .. n .. extension, n + 1
  end
  names[name] = true
  return name
end

-- The contents of a file, or an error that names it.
local function contents(file)
  local ok, text = pcall(file.read)
  if not ok then error(file.path .. ": " .. tostring(text):match("^[^\n]*"), 0) end
  return text
end

-- The words after each directive `name` of a qmldir file.
local function directives(text, name)
  local found = {}
  for line in text:gmatch("[^\n]+") do
    local words = {}
    for word in line:match("^[^#]*"):gmatch("%S+") do table.insert(words, word) end
    if table.remove(words, 1) == name then table.insert(found, words) end
  end
  return found
end

local function is_uri(uri)
  for part in (uri .. "."):gmatch("([^.]*)%.") do
    if not part:match("^[%a_][%w_]*$") then return false end
  end
  return true
end

-- The QML module that qml/qmldir of a component names, if any.
function qml_module(component)
  local kind = (component.folder .. "/"):match("^src/(%a+)/")
  if kind ~= "bin" and kind ~= "libs" and kind ~= "tests" then return nil end
  local qmldir = project_file(component.folder .. "/qml", "qmldir")
  if not qmldir then return nil end
  local text = contents(qmldir)
  local names = directives(text, "module")
  if #names == 0 then return nil end
  local uri = names[1][1] or ""
  if #names > 1 or #names[1] > 1 or not is_uri(uri) then
    error(qmldir.path .. ": expected one valid QML module URI", 0)
  end
  local module = { uri = uri, qmldir = qmldir.path, major = 1, minor = 0, typeinfo = "easypp.qmltypes" }
  local versions = directives(text, "export")
  if #versions > 0 then
    local major, minor = (versions[1][1] or ""):match("^(%d+)%.(%d+)$")
    module.major, module.minor = tonumber(major), tonumber(minor)
    if #versions > 1 or #versions[1] > 1 or not major or module.major > 254 or module.minor > 254 then
      error(qmldir.path .. ": expected one QML export version such as 2.0", 0)
    end
  end
  return module
end

-- The folder and stem of the header behind moc_a.cpp or private/moc_a.cpp.
local function moc_header(include)
  local folder, name = include:match("^(.-)/?([^/]+)$")
  local stem = (name or ""):match("^moc_(.*)%.cpp$")
  if not stem or include:match("^/") or ("/" .. folder .. "/"):match("/%.%.?/") then return nil end
  return folder, stem
end

-- The header of a component whose moc output `source` includes, if any.
local function header_for(include, source, headers, needs_moc)
  local folder, stem = moc_header(include)
  local function within(file)
    return folder == "" or ("/" .. file.folder):sub(-#folder - 1) == "/" .. folder
  end
  local found, needed = {}, {}
  for _, header in ipairs(headers) do
    if header.stem == stem and within(header) then
      table.insert(found, header)
      if needs_moc[header.path] then table.insert(needed, header) end
    end
  end
  -- Another header can have the same name and nothing for moc.
  if #needed > 0 then found = needed end
  if #found < 2 then return found[1] end
  local beside = source.folder .. (folder == "" and "" or "/" .. folder)
  for _, header in ipairs(found) do
    if header.folder == beside then return header end
  end
  error(source.path .. ": multiple moc headers match " .. include, 0)
end

-- The names by which sources include moc's output, by the path of its header.
local function included_outputs(component, needs_moc)
  local wanted, any = component.missing(), false
  for name in pairs(wanted) do any = any or moc_header(name) ~= nil end
  if not any then return {}, {} end
  local headers, files = {}, component.files()
  for _, file in ipairs(files) do
    if file.header then table.insert(headers, file) end
  end
  local names, by_name, found = {}, {}, {}
  for _, source in ipairs(files) do
    if source.language == "c++" then
      local includes, problem = source.included()
      if not includes then error("cannot read " .. source.path .. ": " .. problem, 0) end
      for _, include in ipairs(includes) do
        local header = wanted[include] and moc_header(include) and header_for(include, source, headers, needs_moc)
        if header then
          local other = by_name[include]
          if other and other.path ~= header.path then
            error(other.path .. " and " .. header.path .. " both need the generated " .. include, 0)
          end
          by_name[include], names[header.path] = header, include
          table.insert(found, header)
        end
      end
    end
  end
  return names, found
end

-- The files for moc: those with Q_OBJECT or similar macros, and headers whose
-- moc output a source includes.
local function moc_files(component)
  local files, needs_moc = component.meta_objects(), {}
  for _, file in ipairs(files) do needs_moc[file.path] = true end
  local names, headers = included_outputs(component, needs_moc)
  for _, header in ipairs(headers) do
    if not needs_moc[header.path] then
      needs_moc[header.path] = true
      table.insert(files, header)
    end
  end
  for _, file in ipairs(files) do file.included_as = names[file.path] end
  -- Folder by folder: a/b comes before a-b/c.
  local function key(file) return (file.folder .. "/" .. file.name):gsub("/", "\0") end
  table.sort(files, function(a, b) return key(a) < key(b) end)
  return files
end

-- The files for moc, with the `name` of its output, which is `output` in fields.
local function moc_outputs(component)
  local names, found = {}, {}
  local function add(file, name) table.insert(found, { file = file, name = name, output = plain(name) }) end
  local files = moc_files(component)
  -- Reserve the exact names that sources include before giving out others.
  for _, file in ipairs(files) do
    if file.included_as then
      add(file, unique(names, file.included_as:gsub("%.cpp$", ""), ".cpp"))
    end
  end
  for _, file in ipairs(files) do
    if file.source then
      add(file, file.stem .. ".moc")
    elseif not file.included_as then
      add(file, unique(names, "moc_" .. file.stem, ".cpp"))
    end
  end
  return found
end

-- moc also describes the types in a file if a QML module needs that. It adds
-- .json to the name of its output.
local function write_metatypes(name)
  return function(build, command)
    if not build.metatypes then return nil end
    return { "--output-json", writes = command.output_dir .. "/" .. name }
  end
end

-- A file with Q_OBJECT, Q_GADGET or Q_NAMESPACE goes through moc. A header a.hpp
-- gives moc_a.cpp. If a source includes it, that source compiles it as part of
-- its own translation unit. A source a.cpp gives a.moc, for the usual
-- #include "a.moc" at its end.
generator {
  files = "*",
  meta_objects = true,
  includes = "*moc_*.cpp",
  together = true,
  qt = true,
  describe = function(_, component)
    local commands, metatypes = {}, {}
    for _, found in ipairs(moc_outputs(component)) do
      local file, output = found.file, found.output
      local command = moc(output, { input = file.path, included = file.included_as ~= nil })
      if file.source then
        -- It can include the output for a header.
        command.depends_on = { "headers", "moc" }
      else
        command.cmake = "source"
        table.insert(command.command, #command.command, write_metatypes(found.name .. ".json"))
        table.insert(metatypes, output .. ".json")
      end
      table.insert(commands, command)
    end
    if #metatypes > 0 then
      local command = { "moc", "--collect-json", "-o", "{output1}" }
      for _, json in ipairs(metatypes) do table.insert(command, "{output_dir}/" .. json) end
      table.insert(commands, {
        name = "moc --collect-json",
        input = commands[1].input,
        from = metatypes[1],
        reads = { table.unpack(metatypes, 2) },
        outputs = "easypp_metatypes.json",
        cmake = "skip",
        collects = true,
        command = command,
      })
    end
    return commands
  end,
}

-- form.ui gives ui_form.h. Files of GTK have the same extension. The header
-- includes those of the widgets, which can need other libraries. So uic already
-- runs when easypp looks for libraries.
generator {
  files = "*.ui",
  together = true,
  qt = true,
  cmake = "source",
  scan_output = function(file) return file.root() == "ui" and { "uic", "{input}" } or nil end,
  describe = function(files)
    local names, commands = {}, {}
    for _, file in ipairs(files) do
      if file.root() == "ui" then
        table.insert(commands, {
          name = "uic",
          input = file.path,
          outputs = plain(unique(names, "ui_" .. file.stem, ".h")),
          command = { "uic", "{input}", "-o", "{output1}" },
        })
      end
    end
    return commands
  end,
}

-- The files that a resource manifest lists. rcc reports a broken one.
local function resource_files(file)
  local paths = {}
  for _, element in ipairs(xml(file.path, { file = "text()" }) or {}) do
    local _, path = project_file(file.folder, element.value)
    table.insert(paths, path)
  end
  return paths
end

-- res.qrc gives qrc_res.cpp. Resources of a library are linked straight into
-- each program that uses it: inside a static archive the linker would drop
-- their self-registering object.
generator {
  files = "*.qrc",
  together = true,
  packages = "Qt6Core",
  qt = true,
  resource = true,
  cmake = "source",
  describe = function(files)
    -- The resources that easypp writes have these.
    local names = {
      ["qrc_easypp_qml.cpp"] = true,
      ["qrc_easypp_shaders.cpp"] = true,
      ["qrc_easypp_translations.cpp"] = true,
    }
    local identifiers, commands = {}, {}
    for _, file in ipairs(files) do
      local output = unique(names, "qrc_" .. file.stem, ".cpp")
      -- rcc turns its name into a C++ identifier. Distinct filenames can still
      -- produce the same registration symbols.
      local name = plain(file.stem)
      local identifier = file.stem:gsub("[\192-\255][\128-\191]*", "_"):gsub("[^%w_]", "_")
      if identifiers[identifier] then
        local id = ("/" .. output):gsub(".", function(c) return ("%02x"):format(c:byte()) end)
        name = "easypp_qrc_{component_id}" .. id
        identifier = name
      end
      identifiers[identifier] = true
      table.insert(commands, {
        name = "rcc",
        input = file.path,
        imports = resource_files(file),
        outputs = plain(output),
        command = { "rcc", "--name", name, "{input}", "-o", "{output1}" },
      })
    end
    return commands
  end,
}

local function check_registered_types(component)
  for _, file in ipairs(component.meta_objects()) do
    for line in (file.source and contents(file) or ""):gmatch("[^\n]+") do
      local word = line:match("^%s*([%w_]+)")
      if word == "QML_ELEMENT" or word == "QML_NAMED_ELEMENT" then
        error(file.path .. ": declare QML-registered C++ types in headers", 0)
      end
    end
  end
end

-- The QML files of a component, except those that it already lists in a .qrc.
local function qml_files(component, folder, module)
  local listed, files = {}, {}
  for _, file in ipairs(component.files()) do
    if file.name:match("%.qrc$") then
      for _, path in ipairs(resource_files(file)) do listed[canonical(path) or ""] = true end
    end
  end
  for _, file in ipairs(component.files()) do
    local extension = file.name:match("%.(%w+)$")
    if (file.folder .. "/"):sub(1, #folder + 1) == folder .. "/"
      and (extension == "qml" or extension == "js" or extension == "mjs" or file.name == "qmldir")
      and (module and file.folder == folder and file.name == "qmldir" or not listed[canonical(file.path)])
    then
      table.insert(files, file)
    end
  end
  return files
end

-- What moc found in the libraries of a QML module. Qt's own are in a folder
-- near its tools.
local function foreign_types(build, command)
  local tools = command.program:match("^(.*)[/\\][^/\\]*$") or "."
  local prefix = tools:match("^(.*)[/\\][^/\\]*$") or "."
  local folder
  for _, path in ipairs({ tools .. "/metatypes", prefix .. "/metatypes", prefix .. "/lib/metatypes" }) do
    folder = folder or canonical(path) and path
  end
  local files = {}
  for _, flag in ipairs(folder and build.link_flags or {}) do
    local module = flag:match("^%-lQt6(.*)")
    local path = module and folder .. "/qt6" .. module:lower() .. "_metatypes.json"
    if path and canonical(path) then table.insert(files, path) end
  end
  table.move(build.library_metatypes, 1, #build.library_metatypes, #files + 1, files)
  if #files == 0 then return nil end
  return { "--foreign-types", table.concat(files, ","), reads = files }
end

-- QML files become resources. Those of a module also register its C++ types.
generator {
  files = { "*.qml", "qmldir" },
  together = true,
  qt = true,
  resource = true,
  cmake = "skip",
  describe = function(owned, component)
    local module = qml_module(component)
    if module then
      check_registered_types(component)
    else
      local has_qml = false
      for _, file in ipairs(owned) do has_qml = has_qml or file.name ~= "qmldir" end
      if not has_qml or component.folder:match("^src/thirdparty/") then return nil end
    end
    local folder = component.folder .. (module and "/qml" or "")
    local files = qml_files(component, folder, module)
    if #files == 0 then return nil end

    local library = component.folder:match("^src/libs/(.+)$")
    local prefix = module and "/qt/qml/" .. module.uri:gsub("%.", "/") or library and "/libs/" .. library or "/"
    local manifest = { plain('<RCC><qresource prefix="' .. escape(prefix) .. '">\n') }
    local function add(alias, source)
      table.insert(manifest, '  <file alias="' .. plain(escape(alias)) .. '">' .. source .. "</file>\n")
    end
    local commands, typeinfo, paths = {}, module and module.typeinfo, {}
    if module then
      local command = {
        "qmltyperegistrar", "--import-name", module.uri,
        "--major-version", ("%d"):format(module.major), "--minor-version", ("%d"):format(module.minor),
        "--generate-qmltypes", "{output2}", "-o", "{output1}",
      }
      local metatypes = {}
      for _, found in ipairs(moc_outputs(component)) do
        if not found.file.source then
          table.insert(metatypes, found.output .. ".json")
          table.insert(command, "{output_dir}/" .. found.output .. ".json")
        end
      end
      table.insert(command, foreign_types)
      table.insert(commands, {
        name = "qmltyperegistrar",
        input = module.qmldir,
        reads = metatypes,
        outputs = { "easypp_qml_registration.cpp", typeinfo },
        command = command,
      })
      add(typeinfo, typeinfo)
    end
    for i, file in ipairs(files) do
      paths[i] = file.path
      local path = file.folder .. "/" .. file.name
      add(path:sub(#folder + 2), "{project}" .. plain(escape(file.path)))
    end
    table.insert(manifest, "</qresource></RCC>\n")
    table.insert(commands, {
      name = "rcc (QML)",
      input = paths[1],
      from = "easypp_qml.qrc",
      reads = module and typeinfo,
      imports = paths,
      outputs = "qrc_easypp_qml.cpp",
      packages = "Qt6Qml",
      command = { "rcc", "--name", "easypp_qml_{component_id}", "{input}", "-o", "{output1}" },
      writes = { ["easypp_qml.qrc"] = manifest },
      qml = { base = folder, prefix = prefix, files = paths, module = module },
    })
    return commands
  end,
}
