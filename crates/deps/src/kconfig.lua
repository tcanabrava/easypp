-- KConfig classes. A .kcfgc file names its schema with File=, relative to its
-- own folder.
generator {
  name = "kconfig",
  files = "*.kcfgc",
  qt = true,
  outputs = { "{stem}.cpp", "{stem}.h" },
  command = { "kconfig_compiler_kf6", "{import1}", "{input}", "-d", "{output_dir}" },
  -- The generated source includes the output of moc if the class has a Q_OBJECT.
  moc = "moc_{stem}.cpp",
  includes_moc = true,
  packages = "<KConfigSkeleton>",
  cmake_function = { "KF6Config", "kconfig_add_kcfg_files" },
  describe = function(file)
    for line in file.read():gmatch("[^\r\n]+") do
      local key, value = line:match("^%s*([^=]-)%s*=%s*(.-)%s*$")
      if key == "File" then
        local schema, path = project_file(file.folder, value)
        if not schema then error("KConfig schema " .. path .. " does not exist", 0) end
        return { imports = path }
      end
    end
    error("missing File= schema", 0)
  end,
}
