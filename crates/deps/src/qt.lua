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
  local module = { uri = uri, qmldir = qmldir.path, major = 1, minor = 0 }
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

-- The files that need moc, with the name of its output.
local function moc_outputs(component)
  local names, found = {}, {}
  local function add(file, output) table.insert(found, { file = file, output = plain(output) }) end
  local files = component.meta_objects()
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

-- A file with Q_OBJECT, Q_GADGET or Q_NAMESPACE goes through moc. A header a.hpp
-- gives moc_a.cpp. If a source includes it, that source compiles it as part of
-- its own translation unit. A source a.cpp gives a.moc, for the usual
-- #include "a.moc" at its end.
generator {
  files = "*",
  meta_objects = true,
  together = true,
  qt = true,
  describe = function(_, component)
    local commands, metatypes = {}, {}
    for _, found in ipairs(moc_outputs(component)) do
      local file, output = found.file, found.output
      local command = moc(output, { input = file.path, included = file.included_as ~= nil })
      if file.source then
        -- It can include the output for a header.
        command.stage = "moc source"
      else
        command.cmake = "source"
        table.insert(command.command, { "--output-json", metatypes = output .. ".json" })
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
        stage = "collect",
        cmake = "skip",
        collects = true,
        command = command,
      })
    end
    return commands
  end,
}

-- form.ui gives ui_form.h. Files of GTK have the same extension.
generator {
  files = "*.ui",
  together = true,
  qt = true,
  cmake = "source",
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
        imports = resource_files(file.path),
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
      for _, path in ipairs(resource_files(file.path)) do listed[canonical(path) or ""] = true end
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
    local commands, typeinfo, paths = {}, "easypp.qmltypes", {}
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
      table.insert(command, { "--foreign-types", "{foreign_types}" })
      table.insert(commands, {
        name = "qmltyperegistrar",
        input = module.qmldir,
        reads = metatypes,
        outputs = { "easypp_qml_registration.cpp", typeinfo },
        stage = "register",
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
      stage = "bundle",
      packages = "Qt6Qml",
      command = { "rcc", "--name", "easypp_qml_{component_id}", "{input}", "-o", "{output1}" },
      writes = { ["easypp_qml.qrc"] = manifest },
      qml = { base = folder, prefix = prefix, files = paths, module = module },
    })
    return commands
  end,
}
