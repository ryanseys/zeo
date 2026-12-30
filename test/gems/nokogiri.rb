# A C extension over libxml2.
require "nokogiri"
p Nokogiri::HTML("<p>x</p>").at("p").text
__END__
"x"
