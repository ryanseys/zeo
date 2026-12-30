# `..` in a glob names the parent, which no directory listing shows. A gem's
# extconf globs `$srcdir/../src/*.c`, and an empty answer built the extension
# without those sources.
require "tmpdir"
require "fileutils"

Dir.mktmpdir do |root|
  FileUtils.mkdir_p(["#{root}/a/b", "#{root}/src"])
  FileUtils.touch(["#{root}/src/x.c", "#{root}/src/y.h", "#{root}/a/q.c"])
  Dir.chdir("#{root}/a/b") do
    ["../*.c", "..", "../", "../..", "../../src/*.{c,h}", "./../../src/*.c",
     "../../*/*.c", "../b/..", "x/..", "../nope/../*", "../../**/*.c",
     ".././*.c", "../../src/x.c/.."].each { |glob| p [glob, Dir[glob].sort] }
  end
  p Dir["#{root}/a/../src/*.c"].map { |path| path.delete_prefix(root) }
  p Dir.glob("../a/*", base: "#{root}/src").sort
  Dir.chdir(root) { p Dir["a/../*"].sort, Dir["*/.."].sort, Dir["**/../*"] }
end
__END__
["../*.c", ["../q.c"]]
["..", [".."]]
["../", ["../"]]
["../..", ["../.."]]
["../../src/*.{c,h}", ["../../src/x.c", "../../src/y.h"]]
["./../../src/*.c", ["./../../src/x.c"]]
["../../*/*.c", ["../../a/q.c", "../../src/x.c"]]
["../b/..", ["../b/.."]]
["x/..", []]
["../nope/../*", []]
["../../**/*.c", ["../../a/q.c", "../../src/x.c"]]
[".././*.c", [".././q.c"]]
["../../src/x.c/..", []]
["/a/../src/x.c"]
["../a/b", "../a/q.c"]
["a/../a", "a/../src"]
["a/..", "src/.."]
[]
