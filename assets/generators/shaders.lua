-- Qt shaders in shaders/. qsb compiles them to packs, which become resources.

-- The files that a shader includes. The depfile of qsb can omit those that
-- another included file includes.
local function included_files(shader)
  local found, pending = {}, { shader.beside(shader.name) }
  local own = pending[1] and pending[1].path
  while #pending > 0 do
    local file = table.remove(pending)
    if not found[file.path] then
      found[file.path] = true
      for _, name in ipairs(file.included() or {}) do
        local other = file.beside(name)
        if other then table.insert(pending, other) end
      end
    end
  end
  if own then found[own] = nil end
  return sorted(found)
end

generator {
  files = { "*.vert", "*.frag", "*.comp" },
  within = "shaders",
  together = true,
  packages = "Qt6Core",
  qt = true,
  resource = true,
  counted = { "qsb", "shaders" },
  cmake_directory = "qt-shaders",
  describe = function(files, component)
    local root = component.folder .. "/shaders/"
    local commands, packs, entries = {}, {}, {}
    for _, file in ipairs(files) do
      local name = (file.folder .. "/" .. file.name):sub(#root + 1) .. ".qsb"
      local pack = plain("shaders/" .. name)
      local compute = file.name:match("%.comp$")
      table.insert(packs, pack)
      table.insert(entries, '  <file alias="' .. escape(name) .. '">' .. escape("shaders/" .. name) .. "</file>\n")
      table.insert(commands, {
        name = "qsb",
        input = file.path,
        outputs = pack,
        depfile = pack .. ".d",
        depfile_format = "qsb",
        tracks = included_files(file),
        command = {
          "qsb", "--glsl", compute and "310es,430" or "100es,120,150", "--hlsl", "50", "--msl", "12",
          file.name:match("%.vert$") and "-b" or {},
          { "-g", build = "debug" },
          { "-O", build = "release", program = "spirv-opt" },
          "--depfile", "{depfile}", "-o", "{output1}", "{input}",
        },
      })
    end
    local prefix = "/shaders"
    local module = qml_module(component)
    if module then
      prefix = "/qt/qml/" .. module.uri:gsub("%.", "/") .. "/shaders"
    end
    table.insert(commands, {
      name = "rcc (shaders)",
      input = commands[1].input,
      from = "easypp_shaders.qrc",
      reads = packs,
      outputs = "qrc_easypp_shaders.cpp",
      command = { "rcc", "--name", "easypp_shaders_{component_id}", "{input}", "-o", "{output1}" },
      writes = {
        ["easypp_shaders.qrc"] = '<RCC><qresource prefix="' .. prefix .. '">\n' .. table.concat(entries)
          .. "</qresource></RCC>\n",
      },
    })
    return commands
  end,
}
