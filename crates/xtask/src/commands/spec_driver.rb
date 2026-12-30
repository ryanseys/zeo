# What `cargo xtask spec` runs for one spec file: mspec's runner with a
# reporter that writes to a file, one line per event, as it happens. A spec
# file that kills the process still leaves the examples it finished and the
# name of the one it died in, and nothing a spec prints can be mistaken for a
# result.
#
#   B <example>              an example began
#   F <example> \t <why>     it failed or raised
#   L <why>                  the file itself did not load
#   D                        the file ran to its end
#
# The path of the spec file is written into this program, not passed to it: a
# `require` of a literal is compiled with the program, as a program's own files
# are, and a computed one takes another road through the compiler.
require "mspec"

# As mspec's own runners do before they load a spec file.
Warning[:deprecated] = true
Warning[:experimental] = false

class ZeoSpecReport
  def initialize(path)
    @out = File.open(path, "ab")
    @out.sync = true
  end

  def line(kind, *fields)
    @out.write(kind + " " + fields.map { |f| clean(f) }.join("\t") + "\n")
  end

  # `before :each` for every example; mspec passes the example itself.
  def before(state = nil)
    line("B", state.description)
  end

  def exception(e)
    line("F", e.description, e.message)
  end

  private

  def clean(text)
    text.to_s.dup.force_encoding("BINARY").gsub(/[\t\r\n]+/n, " ")[0, 400]
  end
end

report = ZeoSpecReport.new(ENV.delete("XTASK_SPEC_REPORT"))
MSpec.register :before, report
MSpec.register :exception, report
MSpec.setup_env if MSpec.respond_to?(:setup_env)
begin
  require "SPEC_FILE"
rescue Exception => e
  report.line("L", "#{e.class}: #{e.message}")
end
report.line("D")
