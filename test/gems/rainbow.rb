# A coloured string.
require "rainbow"
Rainbow.enabled = true
p Rainbow("x").red
__END__
"\e[31mx\e[0m"
