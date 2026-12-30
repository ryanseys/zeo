# `$LOADED_FEATURES` is the record of what is loaded. A file whose entry the
# program deletes runs again on the next `require` or `autoload`, and `load`
# adds no entry, so a `require` after it runs the file too.

require "tmpdir"

Dir.mktmpdir do |dir|
  part = File.join(File.realpath(dir), "part.rb")
  File.write(part, "module Part; end\nputs 'ran'\n")
  2.times do
    Object.autoload(:Part, part)
    p Object.const_get(:Part)
    p $LOADED_FEATURES.delete(part) == part
    Object.send(:remove_const, :Part)
  end
  load part
  p require(part), require(part)
end

__END__
ran
Part
true
ran
Part
true
ran
ran
true
false
