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

-- moc for a file, or for the header `from` that another command generates.
function moc(output, fields)
  local command = {
    name = "moc",
    stage = "generate",
    cmake = "skip",
    outputs = output,
    depfile = output .. ".d",
    command = {
      "moc", "{moc_flags}", "--output-dep-file", "--dep-file-path", "{depfile}", "{input}", "-o", "{output1}",
    },
  }
  for name, value in pairs(fields) do command[name] = value end
  return command
end
