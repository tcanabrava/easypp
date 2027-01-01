-- Protocol Buffers and gRPC. The headers that a component includes decide
-- which bindings its schemas need.

local bindings = {
  c = {
    option = "--c_out={output_dir}",
    source = ".pb-c.c",
    header = ".pb-c.h",
    plugin = { "protoc-gen-c", "the protobuf-c compiler plugin" },
    arguments = { "--plugin=protoc-gen-c={plugin}" },
    packages = "libprotobuf-c",
  },
  cpp = {
    option = "--cpp_out={output_dir}",
    source = ".pb.cc",
    header = ".pb.h",
    packages = "protobuf",
  },
}

local function inside(file, folder)
  return (file.folder .. "/"):sub(1, #folder + 1) == folder .. "/"
end

local function bind(file, root, kind, service)
  local outputs = { "{relative}" .. kind.source }
  local command = {
    "protoc", "--proto_path={root}", kind.option, "--dependency_out={depfile}",
    table.unpack(kind.arguments or {}),
  }
  if service then
    table.insert(outputs, "{relative}.grpc.pb.cc")
    table.insert(command, "--grpc_out={output_dir}")
    table.insert(command, "--plugin=protoc-gen-grpc={plugin}")
  end
  table.insert(outputs, "{relative}" .. kind.header)
  if service then table.insert(outputs, "{relative}.grpc.pb.h") end
  table.insert(command, "{input}")
  return {
    input = file.path,
    root = root,
    outputs = outputs,
    depfile = "{relative}" .. kind.source .. ".d",
    command = command,
    plugin = service and { "grpc_cpp_plugin", "the gRPC C++ compiler plugin" } or kind.plugin,
    packages = kind.packages,
  }
end

generator {
  name = "protoc",
  install = "the Protocol Buffers compiler",
  resolve = true,
  files = "*.proto",
  together = true,
  directory = "protobuf",
  public = true,
  exact = true,
  depfile_format = "protoc",
  describe = function(files, component)
    -- Schemas import each other by paths from proto/, if all of them are there.
    local root = component.folder .. "/proto"
    local schemas = {}
    for _, file in ipairs(files) do
      if inside(file, component.folder) then
        table.insert(schemas, file)
        if not inside(file, root) then root = component.folder end
      end
    end
    local function included(file, extension)
      local folder = file.folder:sub(#root + 2)
      if folder ~= "" then folder = folder .. "/" end
      return component.includes[folder .. file.stem .. extension]
    end
    local c, cpp, grpc = false, false, false
    for _, file in ipairs(schemas) do
      file.service = included(file, ".grpc.pb.h")
      grpc = grpc or file.service
      c = c or included(file, bindings.c.header)
      cpp = cpp or file.service or included(file, bindings.cpp.header)
    end
    local commands = {}
    for _, file in ipairs(c and schemas or {}) do
      table.insert(commands, bind(file, root, bindings.c))
    end
    for _, file in ipairs(cpp and schemas or {}) do
      local command = bind(file, root, bindings.cpp, file.service)
      -- Services name both libraries, in the order to link them.
      if grpc then command.packages = file.service and { "grpc++", "protobuf" } or {} end
      table.insert(commands, command)
    end
    return commands
  end,
}
