# Highlighted Ruby.
require "rouge"
puts Rouge.highlight("def x; 1; end", "ruby", "html")
__END__
<span class="k">def</span> <span class="nf">x</span><span class="p">;</span> <span class="mi">1</span><span class="p">;</span> <span class="k">end</span>
