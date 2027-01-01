-- Functions that several of these scripts use.

function sorted(set)
  local list = {}
  for name in pairs(set) do table.insert(list, name) end
  table.sort(list)
  return list
end

function by_stem(files)
  local stems = {}
  for _, file in ipairs(files) do
    stems[file.stem] = stems[file.stem] or {}
    table.insert(stems[file.stem], file)
  end
  return stems
end

-- `name` for a field with {placeholders}.
function plain(name) return (name:gsub("[{}]", "%0%0")) end

-- `text` for an XML file.
function escape(text)
  local names = { ["<"] = "&lt;", [">"] = "&gt;", ["&"] = "&amp;", ["'"] = "&apos;", ['"'] = "&quot;" }
  return (text:gsub("[<>&'\"]", names))
end

-- The flags for the preprocessor among those of the compiler, as moc spells them.
local function moc_flags(flags)
  local options = { define = "-D", framework = "-F", include = "-I", search = "-I", system = "-I", undefine = "-U" }
  local words = {}
  for _, flag in ipairs(flags) do
    if options[flag.kind] then
      table.insert(words, options[flag.kind] .. flag.value)
    elseif flag.kind == "header" or flag.kind == "macros" then
      table.insert(words, "--include")
      table.insert(words, flag.value)
    end
  end
  return words
end

-- moc needs the macros and folders of the component to see what the compiler does.
local function component_flags(build)
  local words = moc_flags(build.flags)
  table.insert(words, "--include")
  table.insert(words, build.predefines)
  words.reads = build.predefines
  return words
end

local function file_flags(_, command) return moc_flags(command.flags) end

-- moc for a file, or for the header `from` that another command generates.
function moc(output, fields)
  local command = {
    name = "moc",
    -- The file can include any of them, such as the header that uic writes.
    depends_on = "headers",
    cmake = "skip",
    outputs = output,
    depfile = output .. ".d",
    command = {
      "moc", component_flags, "--output-dep-file", "--dep-file-path", "{depfile}", "{input}", "-o", "{output1}",
      file_flags,
    },
  }
  for name, value in pairs(fields) do command[name] = value end
  return command
end
