-- Qt shaders in shaders/. qsb compiles them to packs, which become resources.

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
