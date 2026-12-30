# A message built with the block form.
require "mail"
m = Mail.new do
  from "a@b.c"
  to "d@e.f"
  subject "s"
  body "b"
end
p m.to, m.subject
__END__
["d@e.f"]
"s"
