# A file two others need runs at the first `require` that reaches it. Here the
# main program asks for it on its first line, and a file required from inside a
# module body asks again. zeo gave the file to the second one, so the constant
# was missing between the two.
require_relative "a_shared_file_runs_at_its_first_require/shared"

module Host
  p Shared::NAME
  require_relative "a_shared_file_runs_at_its_first_require/part"
  p Part
end
p Shared::NAME
__END__
shared runs
"shared"
false
part runs
"shared"
"shared"
