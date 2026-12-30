# A BOX requires out of the pack too, and gets its own private copy. Ruby answers
# the same with the pack's directory on `-I`.
#@ ruby: -W:no-experimental
#@ env: RUBY_BOX=1
#@ zeo: --embed-sources features/a_box_requires_out_of_the_embedded_pack/lib

$LOAD_PATH.unshift(File.expand_path("a_box_requires_out_of_the_embedded_pack/lib", __dir__))
require_relative "a_box_requires_out_of_the_embedded_pack/prog"
__END__
"hi main"
true
"hi box"
