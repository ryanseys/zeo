# A drawn table.
require "tty-table"
puts TTY::Table.new(["a"], [[1]]).render(:ascii)
__END__
+-+
|a|
+-+
|1|
+-+
