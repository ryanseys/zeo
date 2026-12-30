# An ERB template through the common interface.
require "tilt"
p Tilt["erb"].new { "<%= 1+1 %>" }.render
__END__
"2"
