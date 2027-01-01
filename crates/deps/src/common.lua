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
